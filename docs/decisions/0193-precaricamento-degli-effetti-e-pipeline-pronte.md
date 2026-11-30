# ADR-0193: Precaricamento degli effetti e pipeline pronte prima del primo sparo

- Stato: Accettata
- Data: 2026-11-30
- Milestone: M10
- Precisa: [ADR-0110](0110-camera-luci-ed-estrazione.md) (l'estrazione al primo frame di ogni
  mondo), [ADR-0151](0151-particelle-nel-frame.md) (pipeline delle particelle create prima del
  primo frame che le disegna), [ADR-0154](0154-emettitori-e-decals-nelle-scene.md) (effetti
  nella cache prima del primo uso)

## Contesto

Il report di M9 (sezione "Prestazioni") ha misurato uno scatto al primo sparo dopo l'avvio: sulla
RX 9070 XT, build release a 2560 × 1440, il frame del primo sparo sul bot ha avuto 346 ms di
estrazione e 172 ms di cattura invece di 0,06 e 16. Le cause sono due regole di "primo uso":

- la cache dell'estrazione legge un file di effetto, ne carica texture e mesh e lo manda alla GPU
  la prima volta che un frame lo usa (ADR-0154); gli effetti dello sparo (fiammata, tracciante,
  sangue) li usa per la prima volta il frame del primo sparo, scintille e polvere quello del
  primo colpo su un muro;
- il renderer crea le pipeline delle particelle (simulazione, ordinamento delle `Alpha`, disegno
  degli sprite o delle mesh) al primo frame che ha particelle vive (ADR-0151, come le pipeline
  delle mesh di ADR-0028): ogni pipeline è una compilazione del driver, decine di millisecondi
  su una GPU vera e secondi su lavapipe.

Il trainer è un gioco di mira: mezzo secondo di blocco proprio al primo sparo non è accettabile.
Il design (§6) vuole 240 fps; la DoD di M9 che l'utente lo giochi senza problemi di feel.

## Decisione

**Precaricamento** (`RenderExtract::preload(mondo, gpu) -> Preload`, `ferro_app::render`):

- carica nella cache ogni effetto che il mondo può usare, cioè i file di `used_effects(mondo)`:
  gli effetti dei `ParticleEmitter` (anche di quelli spenti, `autoplay: false`, che un gioco può
  accendere) e tutti i file dei `ShotEffects` (bocca, tracciante, impatti, sangue), in ordine di
  percorso, con le loro texture e mesh, come li caricherebbe il primo frame che li usa (stessa
  cache, stessi controlli, stesse diagnostiche);
- carica l'atlas dei decals quando il mondo ha decals statici o tiratori i cui spari lasciano fori
  (la regola di ADR-0154, anticipata al precaricamento);
- chiede al backend di preparare le pipeline degli effetti caricati
  (`RenderBackend::warm_up(effetti)`, sotto);
- restituisce cosa è pronto: gli effetti caricati, quelli che non si caricano (con il messaggio e
  le diagnostiche del file), se l'atlas è pronto e l'eventuale errore della preparazione delle
  pipeline. Un effetto che non si carica resta in cache come fallimento, come sempre: lo segnala
  il frame che lo usa, con il campo dell'entità (`player:ShotEffects.muzzle[0]`). Il
  precaricamento non aggiunge errori ai frame: un comando offscreen non fallisce per un effetto
  rotto che la sua immagine non disegna (ADR-0111).

**Quando**: al primo frame di ogni mondo. `RenderExtract::extract` chiama `preload` se il mondo
non è ancora stato precaricato, cioè al primo frame dopo `RenderExtract::new` e dopo ogni
`world_rebuilt` (una ricarica a caldo, il `Play` del menu di avvio che ricostruisce il mondo,
ADR-0176). Così la sessione con finestra precarica al primo frame di ogni mondo senza un passo
suo: il frame che apre la finestra (dietro il menu di avvio del trainer) paga il precaricamento
insieme alle pipeline delle mesh che crea comunque. I comandi offscreen lo chiamano esplicitamente
(`Offscreen::preload`) subito dopo aver costruito l'app (o dopo `world_rebuilt`), prima della
prima cattura: `ferro render`, `ferro shot`, `ferro sheet`, gli screenshot degli scenari,
`ferro golden` e `ferro bench`, così il tempo del precaricamento non finisce nei tempi della
prima immagine né nei frame di riscaldamento del bench. Dopo una ricostruzione con la stessa scena
gli effetti sono ancora in cache (`world_rebuilt` tiene quelli che il nuovo mondo usa) e le
pipeline esistono: il precaricamento costa solo le ricerche nella cache.

**Pipeline pronte** (`Renderer::warm_up(effetti) -> Result<usize, RenderError>`,
`ferro_render`): crea subito, se mancano,

- la pipeline di simulazione e, se un emettitore degli effetti è `Alpha`, quella
  dell'ordinamento (le `Additive` non si ordinano, ADR-0151);
- la pipeline di disegno di ogni modo usato dagli emettitori, sprite (`Billboard`,
  `Stretched`) o `Mesh`, per l'immagine finale;
- i bind group delle texture degli emettitori (o dello sprite di default).

Se un emettitore vuole la profondità (`soft_fade` o `collision`), da lì in poi ogni frame crea
anche le pipeline del depth prepass dei suoi batch opachi pur senza disegnarlo (quando l'SSAO è
spento il prepass disegna solo con particelle che lo leggono, ADR-0151): così il frame del primo
sparo non le compila. Le varianti della vista `overdraw` restano al primo uso (vista di debug).
Restituisce il numero di pipeline create; `Renderer::pipeline_count()` conta quelle create finora
(fisse comprese), quindi un test vede che un frame non ne ha compilata nessuna. Gli handle
sconosciuti sono un errore `UnknownHandle`. Il metodo del `RenderBackend` ha un'implementazione
vuota di default: il backend CPU dell'ingresso del bake e i finti dei test non hanno pipeline.

**Decals**: non hanno pipeline proprie. Li assegna ai cluster il compute `light_culling`, creato
con il renderer, e li applica la passata opaca con le pipeline dei materiali, le stesse con e
senza decals (il numero di decals del frame è nel frame uniform, ADR-0153): esistono dal primo
frame che disegna le mesh. Il loro "riscaldamento" è l'atlas: caricato dal precaricamento e legato
al gruppo della luce dal primo frame del mondo, non dal primo foro.

**Cosa resta al primo uso**: un effetto nominato dopo il primo frame del mondo (un `set` della
modalità live su `ShotEffects`, un'entità con effetti creata da un sistema) si carica al primo
frame che lo usa, come prima; le pipeline delle mesh di un modello di materiale che il primo
frame non vede si creano al primo frame che lo vede (ADR-0028).

## Alternative considerate

- **Un passo esplicito della sessione con finestra** ("precarica dopo ogni costruzione del
  mondo"): la sessione ha tre punti in cui il mondo nasce (avvio, ricarica, `Play`) e ogni
  comando offscreen ne ha un altro; nell'estrazione la regola vale per tutti, e l'estrazione è
  l'oggetto che possiede la cache.
- **Precaricare tutti i file di `particles/`**: carica effetti che il mondo non usa (quelli di
  un'altra scena) e niente dice quali pipeline servono davvero.
- **Controllare a ogni frame se il mondo nomina effetti nuovi**: copre anche gli effetti nominati
  dopo il primo frame, ma ogni frame scorre emettitori e tiratori e alloca un insieme di percorsi
  per un caso raro (la modalità live, un'entità creata a runtime) in cui uno scatto si accetta.
- **Creare all'avvio tutte le pipeline del renderer** (ogni modello di materiale, varianti
  specchiate, viste di debug): decine di compilazioni LLVM per ogni test su lavapipe, per varianti
  che la scena non usa.
- **La cache delle pipeline su disco di wgpu** (`PipelineCache`): solo su Vulkan con una feature
  del device, non toglie la prima compilazione dopo un aggiornamento del driver e il problema della
  lettura dei file degli effetti resta.
- **Lasciare lo scatto al frame del primo sparo e nasconderlo** (per esempio con un frame saltato):
  la simulazione va avanti comunque e il giocatore perde mezzo secondo di immagini proprio mentre
  mira.

## Conseguenze

- `ferro_render`: `Renderer::warm_up`, `Renderer::pipeline_count`. `ferro_app::render`:
  `RenderExtract::preload` e `Preload`, `RenderBackend::warm_up` (vuoto di default),
  `Offscreen::preload`. `world_rebuilt` fa ripartire il precaricamento al frame dopo.
- La sessione con finestra non cambia: precarica attraverso la sua estrazione. La CLI (`ferro
  render`, `shot`, `sheet`, `golden`, `bench`) e il runner degli scenari con screenshot chiamano
  `Offscreen::preload` prima della prima cattura.
- Le immagini non cambiano (le pipeline sono le stesse, create prima): le golden restano uguali.
- Misure (2026-11-30, RX 9070 XT, Vulkan, build release, 2560 × 1440, nessun gioco sulla GPU;
  `ferro render scenes/trainer_map.ron --input recordings/window_session.input.ron --seed 9`,
  tempi dei sidecar): prima, il frame del primo sparo (tick 343, uccisione con fiammata,
  tracciante e sangue) aveva 2,24 ms di estrazione e 169,4 ms di cattura alla prima esecuzione di
  una build (cache delle pipeline del driver fredda) e 7,1 ms e 23,6 ms alle esecuzioni dopo
  (cache calda); dopo, 0,03–0,04 ms e 12,7–14,2 ms, come gli altri frame (11,7–17,6 ms di cattura,
  GPU 1,1–1,5 ms) prima e dopo. Il precaricamento (5 effetti, atlas, pipeline) costa 12,5 ms con la
  cache del driver calda; con la cache fredda la compilazione delle pipeline delle particelle
  (circa 150 ms) cade lì, cioè nel primo frame del mondo, non nel primo sparo. Sul percorso
  (`course_session`, che ha già un emettitore di fumo e quindi le pipeline delle particelle dal
  primo frame) l'estrazione del primo sparo passa da 0,60 a 0,04 ms e quella del primo colpo sul
  muro (scintille e polvere) da 6,21 a 0,03 ms. Nella sessione con finestra (test con orologio
  finto e frame offscreen, debug, 320 × 180) il frame del primo sparo dura quanto gli altri
  (1,97 ms contro una mediana di 1,86) e non compila pipeline; senza precaricamento ne compila tre.
- Test: con il backend finto, dopo il primo frame di un mondo ogni effetto usato ha un handle e le
  pipeline sono state chieste, e il frame del primo sparo non carica niente; un effetto
  precaricato e mai usato si ricarica a caldo sul posto; un mondo ricostruito si precarica di nuovo;
  sul GPU (saltati senza adapter), `warm_up` crea le pipeline e il frame dopo, con le stesse
  particelle, non ne crea nessuna; nella sessione con finestra (orologio finto, frame offscreen) il
  frame del primo sparo non compila pipeline e non è un valore anomalo nelle righe dei frame di
  `metrics.jsonl`.

- Su WARP, il rasterizzatore software DX12 di Windows (i runner Windows di GitHub non hanno una
  GPU), il test di `session_gpu` controlla solo che il frame del primo sparo non compili
  pipeline: WARP traduce uno shader in codice per la CPU al suo primo uso, non quando la
  pipeline viene creata, quindi quel frame resta lento anche con tutto precaricato (24,5 s
  contro 60 ms nella prima CI del 2026-11-30). Su lavapipe e sulle GPU vere resta anche il
  controllo dei tempi.
