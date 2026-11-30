# ADR-0156: Effetti dello sparo nel trainer e verifica della DoD di M8

- Stato: Accettata
- Data: 2026-11-29
- Milestone: M8 (definition of done)
- Precisata da: [ADR-0200](0200-screenshot-degli-scenari.md) (`ferro scenario` prende gli screenshot di `shots`)

## Contesto

ADR-0154 e ADR-0155 hanno portato nel mondo emettitori, decals statici ed effetti dello sparo con
il suo suono. La DoD di M8 (design §11) chiede uno "scenario di sparo con muzzle flash, decal,
scintille e suono verificati da screenshot e log eventi". Il runner degli scenari non cattura
ancora gli screenshot (ADR-0160: i tick di `shots` restano `skipped`) e la traccia che li porta,
con le golden degli scenari, non è in `main`. Restano da decidere: con quali contenuti il trainer
mostra gli effetti, come lo scenario mette gli effetti dove un'immagine 960 × 540 li vede, come si
verificano le immagini senza golden e da dove viene il suono dello sparo senza scaricare nulla.

## Decisione

**Contenuti del trainer.**

- `particles/`: i sei effetti di riferimento di `crates/ferro_render/content/particles/`
  (ADR-0152), copiati identici. `textures/decal_atlas.png` e `textures/decal_atlas_normal.png`:
  gli stessi byte dei PNG dell'engine (Git LFS), letti dall'estrazione ai loro percorsi fissi
  (ADR-0154). Sono una copia del gioco perché ogni riferimento è relativo alla sua cartella
  `content/` (design §5), e il gioco li può ritoccare senza toccare l'engine.
- `sounds/gunshot.ron` suona `sounds/gunshot.wav`, generato da codice nel test dei contenuti
  (`tests/gunshot/mod.rs`): 0,6 s mono a 16 bit e 48 kHz, con lo schiocco, il botto, il tonfo a
  85 Hz e una coda breve. Usa solo somme, prodotti, divisioni e arrotondamenti di `f32`, quindi dà
  gli stessi byte su ogni macchina. Il test confronta il file con il suono generato;
  `FERRO_SOUND_BLESS=1` lo riscrive. Volume 0,8–0,9 e pitch 0,96–1,04 variano col seme
  (ADR-0061). Non è `spatial`: chi spara sente la propria arma in testa.
- `ShotEffects` sul giocatore (`prefabs/player.ron`):
  - la fiammata alla bocca, a `(0.12, -0.1, -0.6)` m negli assi della visuale, dove sarebbe la
    bocca di un fucile in prima persona;
  - il tracciante a 250 m/s, la velocità del suo file (il test dei contenuti le confronta);
  - scintille e polvere sul mondo, sangue sui bot;
  - un foro di 10 cm che dura 45 s e svanisce negli ultimi 15;
  - il suono dello sparo.
- I materiali dei bot (`bot_red`, `rifle_black`) hanno `receive_decals: false`.
- Il foro di 10 cm: con i 7 cm del default dell'engine, a 3 m da un muro il foro è un punto di 4
  pixel in un'immagine 960 × 540. Con 10 cm si vede (leggibilità prima di tutto, design §2) e
  resta nella misura di un foro con la scheggiatura in CS2.
- `scenes/fps_course.ron` ha due entità di scenografia dopo quelle del percorso, così gli id del
  percorso non cambiano:
  - una freccia gialla dipinta sul pavimento 3,5 m davanti alla partenza (`Decal`, cella `Arrow`);
  - una colonna di fumo a destra del percorso (`ParticleEmitter` con `start_delay: -4`).
  Si vedono dalla partenza e dalla camera d'insieme.

**Scenario della DoD** (`scenarios/m8_shot_effects.ron`): il giocatore corre verso il muro per 200
tick e si ferma a 3,4 m da esso, con il bot 3 m alla sua sinistra. Spara al muro al tick 270, si
gira verso la testa del bot al 470 e spara al 500. Dalla partenza non basta: a 14 m dal muro e a
10 m dal bot scintille, foro e sangue sono pochi pixel in un'immagine 960 × 540. Le aspettative
dello scenario sono lo `Shot`, il `PlaySound` e il `SoundPlayed` nel tick di ogni sparo e
l'uccisione del bot. `shots` elenca i tick degli screenshot; restano `skipped` finché il runner
non cattura.

**Screenshot e verifica, finché il runner non cattura.** `ferro render scenes/fps_course.ron
--input <out>/session.input.ron --shot ...` riproduce la sessione che lo scenario registra (stesso
hash finale, ADR-0162) e cattura dall'occhio del giocatore. Il test
`crates/ferro_cli/tests/shot_effects.rs` lo fa per sette tick e controlla due cose:

- i contatori di ogni frame: decals in vista (`visible_decals`), particelle vive e draw call delle
  particelle. Sono deterministici perché li calcola la CPU (ADR-0150).
- sonde di pixel nei punti proiettati con la camera del sidecar:
  - la fiammata bianca alla bocca, calcolata come la calcola il sistema (`gameplay::muzzle`);
  - le scintille calde attorno al punto colpito;
  - il cratere scuro del foro;
  - la macchia rossa sulla testa;
  - la freccia gialla al primo frame.

Le soglie sono larghe, e valgono sulla GPU dell'utente e su lavapipe. Le golden degli screenshot
dello scenario arrivano quando il runner catturerà (traccia golden), benedette su lavapipe dopo
averle aperte.

## Alternative considerate

- Una camera ravvicinata accanto al muro nella scena: mostrerebbe foro e scintille, ma non quello
  che vede chi gioca. Correre verso il muro e sparare è l'uso vero.
- Screenshot a risoluzione più alta per i dettagli piccoli: lavapipe è lento oltre 960 × 540, e i
  test GPU girano anche in CI.
- Golden delle immagini di `ferro render` subito: la traccia golden porta gli screenshot degli
  scenari e il loro confronto; due modi di fissare le stesse immagini andrebbero poi tolti.
- Gli effetti dell'engine letti dalla sua cartella: un gioco non può riferirsi a file fuori dal
  proprio `content/` (design §5).
- Un WAV scaricato (CC0): ogni download chiede l'approvazione dell'utente; un suono generato è
  riproducibile e non ha licenze da tenere.
- Più colpi al muro per un gruppo di fori: `look_at` mira al centro di un'entità, quindi i fori
  cadrebbero tutti nello stesso punto.

## Conseguenze

- Cambiano gli hash di ogni scena con il giocatore (`ShotEffects` è un componente registrato) e di
  ogni sessione che spara, anche per le richieste del suono (ADR-0155). Sono rimisurati su Windows
  e su Linux: la sessione di M6, il controller FPS, gli scenari del trainer e quelli della CLI.
- Il sangue di riferimento si legge poco su un bot rosso (rosso su rosso): da tarare con l'utente
  insieme al feel (M9).
- Test: i contenuti (particelle e suono validati e usati, effetti del giocatore coerenti con i
  file, materiali dei personaggi, WAV generato), lo scenario con il suo hash finale fissato, e la
  DoD end to end con contatori e sonde.
