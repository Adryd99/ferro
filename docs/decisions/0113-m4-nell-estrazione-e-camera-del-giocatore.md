# ADR-0113: Il renderer di M4 nell'estrazione — ambiente dei contenuti, luci, stile, evidenziazione e camera del giocatore

- Stato: Accettata
- Data: 2026-11-29
- Milestone: M3 (integrazione di M4)
- Precisata da: [ADR-0192](0192-ferro-bake-e-probe-nelle-scene.md) (i file `.probes` letti
  nell'estrazione, l'avviso dei probe tolto)

## Contesto

L'estrazione di ADR-0110 è nata sul renderer di M3 e lasciava fuori dall'immagine, con un
avviso, tutto ciò che M4 ha portato: luci locali (ADR-0100), modelli `Foliage`, `Transparent` ed
`Emissive` ed evidenziazione dei nemici (ADR-0101), ambiente HDR, cielo procedurale cotto come
ambiente e light probe (ADR-0102), file di stile (ADR-0105). ADR-0102 ha tolto
`RenderScene::ambient`, il segnaposto uniforme di ADR-0025, ma l'`Environment` dei contenuti
(ADR-0096) ha ancora il campo `ambient`, che ora non arriva a nulla; mancano invece l'intensità e
la rotazione dell'HDRI e i colori del cielo procedurale, che il renderer accetta. Il formato dei
file `.probes` è della traccia del bake (ADR-0191, non ancora in `main`). Il giocatore del
trainer (`prefabs/player.ron`, ADR-0121) ha l'occhio da cui partono gli spari, ma nessuna camera;
ADR-0120 prova gli spari con l'interpolazione con cui il frame è stato disegnato, quindi la camera
deve stare esattamente lì.

## Decisione

**`Environment` dei contenuti** (precisa ADR-0096):

- `ambient` è tolto: la luce indiretta viene dal cielo (HDRI o procedurale) e dai probe, la sua
  quantità globale è `indirect_intensity` dello stile. Una scena che lo scrive ancora riceve
  l'errore di campo sconosciuto con i campi validi.
- Campi nuovi, con i default del renderer: `hdri_intensity` (1, ≥ 0) e `hdri_rotation_degrees`
  (0, finito), cioè `intensity` e `rotation_degrees` dell'`Environment` del renderer per
  `sky_hdri`; `sky: Sky(zenith, horizon, ground, intensity)`, il cielo procedurale (sfondo e luce
  indiretta senza HDRI, ADR-0024, ADR-0102).
- `Environment::issues` controlla i limiti del renderer (colori e intensità finiti ≥ 0, rotazione
  finita, direzione del sole finita e non nulla); il caricatore li segnala nel punto del file
  (`environment.sky.intensity`), l'estrazione li ricontrolla a runtime (`--set`) e con un valore
  fuori dai limiti disegna l'ambiente di default con un errore `Environment.<campo>`.
- La risorsa è nello stato: cambia l'hash di ogni scena, e gli hash fissati nei test vanno
  rimisurati su Windows e su Linux.

**Estrazione** (precisa ADR-0110):

- **Luci**: `PointLight` e `SpotLight` diventano `Light::Point` e `Light::Spot` in
  `RenderScene::lights`, in ordine di entità, alla posa interpolata. Oltre il budget di 1024
  (ADR-0100) si disegnano le prime 1024 e la prima esclusa è un errore che dice quante sono.
  `RenderFrame::lights` e `LightDesc` spariscono.
- **Cielo**: `sky` va sempre in `RenderScene::sky`. `sky_hdri` si carica dall'`AssetDb` (`.hdr` ed
  `.exr` come `Rgba16Float`, `.ktx2` come è salvato) e si cuoce una volta per file con
  `add_environment` (anche i fallimenti restano in cache fino a una ricarica); il frame ha
  `RenderScene::environment` con `hdri_intensity` e `hdri_rotation_degrees`. Un'immagine che non
  si carica o non è equirettangolare è un errore `Environment.sky_hdri` con le diagnostiche del
  file, e si disegna il cielo procedurale.
- **Probe**: in questo ramo non c'è un lettore dei file `.probes` (ADR-0191): con
  `Environment.probes` il frame ha un avviso (registrato una volta) e nessuna griglia, e la luce
  diffusa indiretta resta quella del cielo. Il lettore si aggiunge in un punto solo (la
  conversione dell'ambiente, `skies` in `ferro_app/src/render/environment.rs`) insieme a
  `add_probe_grid` nel `RenderBackend`.
- **Stile**: con la risorsa `Style` il file si legge con `ferro_render::Style::parse` (le stesse
  diagnostiche di file, riga e campo di ADR-0105); la LUT che nomina si legge con
  `Lut3d::parse_cube` e si carica con `add_lut`, una volta per file. Il frame porta il suo
  `Look` (file, valori, LUT caricata) e `Look::settings(base)` è `Style::apply(base, lut)`: le
  catture offscreen lo applicano alle impostazioni della vista chiesta (qualità e debug view
  restano della CLI), la sessione a quelle del frame della finestra
  (`Session::render_settings`). Uno stile o una LUT che non si caricano sono un errore
  `Style.file` con le diagnostiche, e si usa il look di default (o l'ultimo buono dopo una
  ricarica).
- **Materiali**: i cinque modelli del design passano uguali; `alpha_cutoff` e `opacity` si
  copiano come gli altri campi.
- **Evidenziazione**: componente `Highlight { color, tint, outline_px }` (`ferro_scene`, con i
  default e i limiti di ADR-0101: contorno rosso di 2 pixel, niente tinta). Ogni istanza prende
  l'`Highlight` della sua entità o del primo antenato per `Attachment` che ne ha uno, così
  `"Highlight": ()` sulla radice di un bot (anche come override nella scena) evidenzia corpo,
  testa e arma. È stato simulato: lo accende e lo spegne il gioco (design §6), e si vede negli
  snapshot. Nessun contenuto del trainer lo usa (nessun contorno di default).
- **Ricarica a caldo** (ADR-0098): file di stile, LUT e HDRI cambiati si rileggono come i
  materiali; un file che non si carica più lascia l'ultima versione buona e torna in
  `ReloadReport::failed` con le sue diagnostiche. Una ricostruzione del mondo tiene in cache solo
  stile, LUT e HDRI che il mondo nuovo usa.

**Camera del giocatore** (precisa ADR-0112 e ADR-0121):

- Il prefab `prefabs/player.ron` dà al figlio `eye` una `Camera(primary: true)`: in ogni scena
  con il giocatore la camera di default è il suo occhio (`player/eye`).
- Il frame mette la camera alla posa interpolata dell'occhio (le pose di `begin_tick` e `alpha`,
  ADR-0110) con la rotazione di `ferro_input::shown_view` (ADR-0112); la sessione ricorda l'`alpha`
  del frame estratto e lo passa a `set_shown` dopo il present. È l'interpolazione con cui
  ADR-0120 prova lo sparo (la posa mostrata del tiratore e l'altezza dell'occhio): lo sparo parte
  dal punto da cui il giocatore guardava, a meno degli arrotondamenti (un test lo verifica entro
  1e-5 m con il giocatore in corsa).

## Alternative considerate

- `ambient` mappato su `indirect_intensity`: due manopole per la stessa cosa (scena e stile) e un
  "colore ambiente uniforme" che il renderer non ha più.
- Intensità e rotazione dell'HDRI nello stile: il cielo appartiene alla scena (design §5), lo
  stile è il look globale del gioco.
- Evidenziazione come impostazione di presentazione fuori dallo stato: il gioco dovrebbe dire al
  renderer, per un'altra strada, quali entità sono nemici; con un componente lo decidono le sue
  regole, in modo deterministico e visibile negli snapshot.
- Evidenziazione solo sul `MeshRenderer` dell'entità: una scena non scrive componenti sui figli
  di un prefab, quindi un bot di prefab non si potrebbe evidenziare.
- Un lettore dei probe con un formato scelto qui: entrerebbe in conflitto con ADR-0191.
- Camera implicita sull'entità con `Eye`: un caso speciale nella scelta della camera; il dato
  esplicito nel prefab è più semplice e resta scavalcabile con `--camera`.

## Conseguenze

- Cambiano gli hash di tutte le scene (la risorsa `Environment`) e quelli del percorso
  `fps_course` (la camera dell'occhio): costanti dei test e `course_session.hashes.jsonl`
  rimisurati su Windows e su Linux.
- `RenderBackend` ha anche `add_environment` e `add_lut`; `RenderFrame` ha `look` e non più
  `lights`.
- `ferro shot` e `ferro sheet` di `range_a` e `fps_course` mostrano il look di M4 (stile del
  trainer, cielo procedurale cotto come ambiente, ombre a cascata).
