# ADR-0150: Effetti di particelle — formato `ParticleEffect`, pool ad anello e simulazione senza stato

- Stato: Accettata
- Data: 2026-11-29
- Milestone: M8 (parte render)
- Precisata da: [ADR-0154](0154-emettitori-e-decals-nelle-scene.md) (tempo della scena `(N + alpha) / rate` nell'estrazione, emettitori delle scene)

## Contesto

Il design (§5, §6) vuole particelle su GPU definite in RON (`content/particles/*.ron`): rate o
burst, durata, velocità iniziale e cono, gravità, drag, curve di dimensione e opacità, gradiente di
colore, rotazione, atlas animato, billboard o mesh, collisione opzionale con il depth buffer, pool
fissi per emettitore e un seed per emettitore, perché anche le particelle siano riproducibili nelle
golden. ADR-0007 le dichiara solo visive: mai rilette dalla CPU per il gameplay, mai stato simulato.
Le golden e `ferro render --shot` catturano il tick T dopo una storia di frame qualsiasi: l'immagine
al tempo t non deve dipendere da quanti frame sono stati disegnati prima. Il formato appartiene a
`ferro_render` come lo stile (ADR-0105), che però non legge la cartella `content/` (ADR-0005):
texture e mesh nominate dal file le carica il chiamante.

## Decisione

**Formato** (`ferro_render::ParticleEffect`, serde con `deny_unknown_fields`, JSON Schema):

```ron
// particles/impact_sparks.ron: l'asse +Y dell'emettitore è la normale della superficie colpita.
ParticleEffect(
    emitters: [
        (
            max_particles: 32,               // il pool ad anello
            seed: 1,
            duration: 0.05,
            looping: false,
            spawn: (rate: 0.0, bursts: [(time: 0.0, count: 24)]),
            lifetime: (0.25, 0.5),           // secondi, (min, max)
            shape: Cone(axis: (0, 1, 0), half_angle_degrees: 60.0),
            speed: (3.0, 8.0),               // m/s lungo la direzione di emissione
            gravity: (0.0, -9.81, 0.0),      // m/s², spazio del mondo
            drag: 1.5,                       // 1/s, lineare
            size: [(0.0, 0.02), (1.0, 0.01)],        // metri, curva sull'età normalizzata
            size_scale: (0.8, 1.2),                  // fattore casuale per particella
            opacity: [(0.0, 1.0), (1.0, 0.0)],
            color: [(0.0, (10.0, 6.0, 2.5)), (1.0, (3.0, 0.8, 0.2))], // radianza lineare HDR
            rotation: (initial: (0.0, 360.0), speed: (0.0, 0.0)),     // gradi, gradi/s
            texture: None,                   // oppure "textures/smoke_atlas.png"
            atlas: (columns: 1, rows: 1, animation: Still), // Random, OverLife, Fps(24.0)
            render: Stretched(scale: 0.025), // Billboard | Stretched(scale) | Mesh("meshes/x.glb")
            blend: Additive,                 // | Alpha
            lighting: Unlit,                 // | Lit
            emissive: 1.0,
            soft_fade: 0.0,                  // metri, 0 = bordo netto
            collision: (restitution: 0.35, friction: 0.3),
        ),
    ],
)
```

- Ogni campo dell'emettitore ha un default (pool 64, durata 1 s, vita 1 s, punto, velocità 1 m/s,
  dimensione 0,1 m, bianco opaco, billboard alpha non illuminato, `emissive: 1`); `spawn` deve
  avere un `rate` positivo o almeno un burst.
- **Forme**: `Point` (direzione uniforme sulla sfera), `Sphere(radius)` (posizione uniforme nella
  palla, direzione radiale), `Cone(axis, half_angle_degrees, radius)` (direzione uniforme nel cono,
  posizione su un disco perpendicolare all'asse), `Box(half_extents, axis, half_angle_degrees)`
  (posizione uniforme nel box, direzione nel cono dell'asse). `axis` predefinito +Y. Convenzione
  dei contenuti: per gli impatti +Y è la normale, per bocca dell'arma e traccianti è -Z (il
  `forward` di `Transform`).
- **Curve**: liste di chiavi `(t, valore)` lineari a tratti, da 1 a 8 chiavi con `t` in `0..=1` non
  decrescente (due chiavi con lo stesso `t` fanno un gradino); prima della prima chiave e dopo
  l'ultima vale il valore estremo. Il colore è un gradiente lineare di radianze HDR.
- **Atlas**: `columns × rows` fotogrammi in ordine di riga dall'alto a sinistra; `Still` (il primo),
  `Random` (uno a caso per particella), `OverLife` (tutti una volta nella vita), `Fps(f)` (in
  ciclo). Senza `texture` si usa un disco morbido generato dal renderer.
- **Limiti** (errori con percorso del campo): 1–8 emettitori; pool 1–16384, al massimo 1024 per
  `blend: Alpha` (ordinate in un workgroup, ADR-0151) e 2048 con `collision`; durata in `(0, 600]`
  s; `rate` 0–10000 al secondo; al massimo 16 burst, ognuno con `time` in `[0, duration)` e
  `count` tra 1 e il pool; vita `0 < min <= max <= 60` s, al massimo 4 s con `collision`; velocità
  0–1000 m/s; `drag` 0–100; gravità finita fino a 1000 m/s²; dimensioni 0–100 m; fattore di
  dimensione 0–100; opacità 0–1; radianze 0–10000; rotazioni finite (velocità fino a 36000 °/s);
  atlas 1–64 colonne e righe, `Fps` in `(0, 240]`; `Stretched(scale)` 0–10 s; forme con misure
  finite non negative, assi non nulli e semiaperture 0–180°; `emissive` 0–10000; `soft_fade`
  0–100 m; restituzione e attrito 0–1. Range `(min, max)` con `min <= max`.
- **Lettura**: `ParticleEffect::parse(text, file) -> Result<ParticleEffect, Vec<Diagnostic>>` legge
  con `RonSlice::document(file, text).parse()` (file, riga, colonna, percorso completo
  `emitters[1].blend`, atteso e trovato, "did you mean" per campi e varianti, ADR-0093), poi
  `validate()` raccoglie **tutti** i problemi di limiti, posizionati con `RonSlice::place`.
  `ParticleEffect::asset_paths()` elenca texture e mesh nominate; `end_time()` dice dopo quanti
  secondi dall'avvio un effetto senza `looping` non ha più particelle.

**Effetti caricati e istanze nella scena** (dati semplici, ADR-0020):

- `Renderer::add_particle_effect(label, &effect, &ParticleAssets) -> ParticleEffectHandle`, con
  `ParticleAssets { textures, meshes }` che mappano i percorsi dell'effetto negli handle già
  caricati con `add_texture` e `add_mesh`; un percorso mancante è un errore con il campo.
  `update_particle_effect(handle, ...)` lo sostituisce sul posto (ricarica a caldo, design §5).
- `RenderScene::time` (secondi, `f64`, origine scelta dal chiamante: di norma `(tick + alpha) /
  tick_rate`) e `RenderScene::particles: Vec<ParticleInstance { effect, transform, start_time,
  stop_time, seed }>`. **Riavvio** = `ParticleInstance::restart(t)` (nuovo `start_time`, nessuno
  stop), **arresto** = `stop(t)` (niente nascite da `t`, le particelle vive finiscono la vita),
  **distruzione** = togliere l'istanza dalla lista (le sue particelle spariscono subito). Il
  renderer non tiene emettitori propri tra un frame e l'altro.
- Un'istanza mostra una corsa del suo effetto alla volta: un riavvio fa sparire subito le
  particelle della corsa precedente (erano funzione del vecchio inizio). Un effetto che si
  sovrappone a se stesso, come la fiammata con il suo fumo a fuoco automatico (circa 10 colpi al
  secondo contro 0,5–0,9 s di fumo), usa un'istanza per colpo con `with_seed(numero del colpo)`,
  tolta quando è passato `ParticleEffect::end_time()`; il riavvio serve agli effetti che
  ricominciano da capo, come un fumo riacceso.
- Le particelle vivono nello spazio dell'emettitore al tempo del frame: posizioni e direzioni
  iniziali si trasformano con la `transform` corrente (la scala scala solo la forma di emissione),
  gravità e drag agiscono nello spazio del mondo. Un emettitore che si muove porta con sé le sue
  particelle (la fiammata sull'arma); le scie nel mondo di emettitori in movimento non sono in v1
  (nessun bisogno del trainer: gli impatti sono fermi).

**Calendario e pool ad anello** (CPU, `f64`, esatto e ripetibile):

- In un ciclo di `duration` nascono le particelle del `rate` ai tempi `k / rate` (`k / rate <
  duration`) e quelle dei burst ai loro tempi; l'indice di nascita cresce col tempo, a parità di
  tempo prima i burst (in ordine di file) e poi il rate. Con `looping` i cicli si ripetono, senza
  ce n'è uno solo; con uno stop non nasce nulla a tempi `>= stop`.
- Il pool ha N posti: l'indice `i` occupa il posto `i mod N` finché non nasce `i + N` (si
  sovrascrive sempre il più vecchio, nessuna free list). Al tempo t sono vive le particelle tra le
  N nate più di recente con età minore della loro vita. La CPU percorre solo quelle N (lavoro
  limitato dal pool, non dal rate) e manda alla GPU indice, età e vita di ogni particella viva.
  I conteggi delle nascite saturano a `u64::MAX`: un'età assurda (1e18 s) non va in overflow.

**Numeri casuali**: hash intero PCG (Jarzynski e Olano, 2020) di `(seed, indice, attributo)`, nessuno
stato in virgola mobile; il seed dell'emettitore è l'hash del seed dell'istanza, del seed del file e
dell'indice dell'emettitore nell'effetto. Un valore in `[0, 1)` sono i 24 bit alti dell'hash per
2⁻²⁴, uguale su CPU e GPU. La vita la estrae la CPU; velocità, direzione, posizione, dimensione,
rotazione e fotogramma la GPU.

**Simulazione senza stato** (compute, ogni frame, ADR-0151): ogni particella viva si valuta da
zero all'età corrente.

- Senza collisione: forma chiusa del moto con drag lineare `k` e gravità `g`:
  `v(t) = v0·e^(-kt) + g·f`, `p(t) = p0 + v0·f + g·(t - f)/k` con `f = (1 - e^(-kt))/k` (serie di
  Taylor per `kt` piccolo, `k = 0` incluso).
- Con `collision`: passo fisso di 1/128 s dalla nascita (ogni passo è la stessa forma chiusa, poi un
  ultimo passo frazionario fino all'età): dopo ogni passo la fine del passo si proietta sullo
  schermo e si legge il depth prepass a un campione **di questo frame** nel suo pixel. La superficie
  è il **piano** di quel pixel: passa per la posizione nel mondo del centro del pixel (ricostruita
  dalla profondità) con la normale del prepass. Il passo la colpisce se la fine è dietro il piano,
  l'inizio davanti (con 5 cm di margine per le precisioni di profondità, normali e ultimo
  rimbalzo) e la particella va verso il piano; allora torna dove il passo lo attraversa, 2 mm
  davanti, e rimbalza: `v' = (1 - friction)·v_t - restitution·v_n`. Il piano, invece della
  profondità lungo il raggio della particella, rende il test esatto sulle superfici piane a ogni
  risoluzione e angolo di vista (la profondità del centro del pixel su un pavimento visto di
  taglio sbaglia di vari centimetri: le scintille veloci lo attraversavano) e lascia passare le
  particelle dietro gli oggetti in primo piano (l'inizio del passo è molto dietro il loro piano).
  Fuori schermo, dietro la camera o sul cielo non collide.
- L'immagine al tempo t dipende solo dalla scena al tempo t (e, con le collisioni, dalla profondità
  dello stesso frame): due renderer danno gli stessi byte, e la storia dei frame non conta.

## Alternative considerate

- Simulazione con stato a passo fisso, avanzata frame dopo frame: le collisioni userebbero la
  profondità dei frame in cui i passi sono stati eseguiti e le nascite le posizioni dell'emettitore
  di quei frame, quindi la cattura al tick T dipenderebbe dalla storia; servirebbero inoltre
  emettitori con identità e memoria nel renderer, contro la scena come dati di ADR-0020.
- Free list con contatori atomici sulla GPU: l'ordine dei posti cambia tra un'esecuzione e l'altra.
- RNG con stato in virgola mobile per particella: dipende dall'ordine degli aggiornamenti.
- Calendario e vita calcolati sulla GPU: le differenze di arrotondamento tra CPU e GPU sposterebbero
  nascite e morti ai bordi, e il conteggio delle particelle vive richiederebbe un readback.
- Rifare le collisioni con una ricerca analitica del primo impatto: un rimbalzo solo e più codice;
  il passo fisso gestisce più rimbalzi.

## Conseguenze

- Il costo di una particella con collisione cresce con l'età (al massimo 512 passi): da qui i
  limiti di vita (4 s) e di pool (2048) degli emettitori con `collision`.
- Il numero di particelle vive è noto alla CPU in ogni frame, anche in finestra
  (`FrameMetrics::live_particles`).
- I test CPU coprono calendario, burst, looping, stop e sovrascrittura del pool; i test GPU
  confrontano le posizioni lette dalla GPU con un riferimento CPU della forma chiusa, il rimbalzo
  sul pavimento e il determinismo (due renderer, storie di frame diverse).
- Precisa ADR-0007: il seed dell'emettitore è quello dell'istanza combinato con quello del file.
