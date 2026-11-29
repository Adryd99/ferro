# ADR-0176: Agganci dei giochi per il gioco in finestra — impostazioni dal vivo, valori dell'HUD, file di fine sessione, avvio e risultati

- Stato: Accettata
- Data: 2026-11-29
- Milestone: M9
- Precisa: [ADR-0112](0112-runner-con-finestra.md) (menu di avvio e dei risultati, ritorno all'avvio,
  sensibilità dalla partita dopo, mirino del giocatore, nuove chiavi `settings.*` e `run.*`),
  [ADR-0173](0173-statistiche-del-trainer.md) (lo storico JSON scritto dal runner) e
  [ADR-0174](0174-impostazioni-del-giocatore.md) (le impostazioni del gioco come base di quelle
  del giocatore)

## Contesto

Tre ADR del trainer hanno chiesto agganci all'engine: ADR-0174 un modo per dare a `ferro run` e
`ferro record` le impostazioni dal vivo del gioco (sensibilità, FOV della camera, mirino) **prima**
che l'app sia costruita; ADR-0173 un aggancio chiamato alla fine di un'esecuzione e alla fine di
una sessione del gioco, con `&World` e la cartella di output, dove il gioco scrive lo storico e il
runner sceglie il nome del file; e l'HUD del trainer legge valori calcolati dal gioco
(`hud::values`) che il runner con finestra non conosce. Il gioco giocabile (§12, DoD di M9) vuole
poi un menu di avvio (sessione standard o drill, preset di difficoltà) e una schermata dei
risultati a fine sessione, che ADR-0112 non ha ("Un menu di avvio: nessun bisogno del trainer per
ora").

`Game` è una struct `Copy` costruita come letterale in sei crate (test di `ferro_app`, della CLI e
del test kit, il modello di `ferro new`): un campo nuovo li romperebbe tutti, compresi quelli fuori
da questa onda.

## Decisione

**Dove stanno.** `ferro_app::hooks::GameHooks` raccoglie gli agganci del gioco, tutti facoltativi
e tutti puntatori a funzione (dati semplici, `Copy`). La funzione `setup` del gioco li registra sul
builder (`AppBuilder::hooks_mut()`), come i sistemi e gli hook di ripristino (ADR-0097); l'app li
porta (`App::hooks()`), così ogni runner che ha un'app li trova, anche dopo una ricostruzione del
mondo. `Game::hooks()` li legge senza costruire un'app (un builder del gioco, come
`Game::registry`), e `Game::live_settings(root)` chiama il primo. `Game` non cambia.

| Aggancio | Firma | Chi lo chiama |
|----------|-------|---------------|
| `live_settings` | `fn(&ContentRoot) -> Result<LiveSettings, Vec<Diagnostic>>` | `ferro run`, `ferro record` (`PlayerSettings::for_game`) prima di costruire l'app |
| `hud_values` | `fn(&World) -> ferro_ui::Values` | la sessione, a ogni frame e a ogni input dei menu |
| `session_ended` | `fn(&World) -> bool` | la sessione, dopo ogni tick |
| `output` | `fn(&World, OutputReason) -> Result<Vec<GameFile>, String>` | la sessione, quando una sessione del gioco finisce e quando un mondo finisce |
| `launch` | `fn(&mut World, &ContentRoot, &Values) -> Result<(), String>` | la sessione, al `Play` del menu di avvio |

**Impostazioni dal vivo.** `LiveSettings { sensitivity: SensitivitySetting, invert_y, fov_y_degrees,
crosshair }`: i valori del gioco per la sensibilità (com'è scritta: `Valorant(0.4)`), l'inversione,
il FOV verticale della camera (`None`: quello della camera) e il mirino dell'HUD (`None`: quello
dell'HUD). `PlayerSettings::for_game(game, root)` sono le impostazioni dell'engine con quelle del
gioco sopra; il file del giocatore (ADR-0177) va sopra queste e la riga di comando
(`SettingsOverrides`: `--sensitivity`, `--fov`, `--volume`, `--frame-cap`, `--no-vsync`) sopra
tutto. Un file del gioco che non si legge è un errore `validation` con file, riga e campo, prima
che la finestra si apra.

**Valori dell'HUD.** `SessionValues` cerca una chiave prima fra quelle del runner (`settings.*`,
`frame.*`, `run.*`, `game.*`, `notice.*`, `start.*`), poi fra quelle del gioco (`hud_values`,
calcolato una volta per frame), poi nel mondo (`Risorsa.campo`, `entità.Componente.campo`).

**File di fine sessione.** Dopo ogni tick la sessione chiede `session_ended(world)`: vero nel tick
in cui una sessione del gioco è finita (il trainer: è stato inviato `SessionEnded`). Allora chiama
`output(world, OutputReason::SessionEnded)`; quando un mondo finisce (una ricostruzione per il
`Play`, per la ricarica a caldo, oppure `Session::finish`) chiama `output(world,
OutputReason::RunEnded)`, per ciò che è ancora aperto. Il gioco restituisce il contenuto dei file
(`GameFile { folder, extension, bytes }`), il runner li scrive in
`<out>/<folder>/<AAAA-MM-GG_hh-mm-ss>.<estensione>`, con data e ora UTC dell'orologio di parete
(`SessionOptions::started_at` più il tempo della sessione; senza, `tick-<N>`), aggiungendo `-2`,
`-3`, ... se il nome è preso: non sovrascrive mai. Cartelle con `..` o assolute ed estensioni vuote
sono errori. Senza cartella di output (`out_dir: None`) non scrive nulla. I file scritti vanno nel
log, fra i `files` del `run.json` del mondo in cui sono scritti (dopo i file dell'esecuzione,
ADR-0014), in `SessionReport::game_files`, nel JSON di `ferro run` e nelle chiavi del runner
`run.saved_file` (il percorso dell'ultimo file, testo) e `run.saved` (booleano, sempre presente).
Un errore del gioco o della scrittura è un avviso a schermo e nel log; la partita continua. La
simulazione non legge l'orologio e non scrive file: lo fa il runner fuori dal tick.
`hooks::write_game_files` è la stessa scrittura per gli altri runner.

**Menu di avvio.** Se il gioco ha `ui/start.ron`, `SessionOptions::start_menu` è vero e la sessione
non è registrata, la sessione si apre sul menu `start` prima del primo tick (niente tick finché è
aperto, come la pausa). Le chiavi `start.*` sono del runner: `start.scene` è la scena da giocare
(all'inizio quella della sessione; un `Choice` del menu la cambia, con i percorsi come valori), le
altre sono scelte del gioco e partono dalla prima opzione del loro `Choice`. `MenuAction::Play` sul
menu di avvio o dei risultati **avvia la partita**: se il mondo non ha mai fatto un tick, non ha già
ricevuto un avvio ed è della scena scelta lo tiene, altrimenti lo ricostruisce dalla scena scelta
(stesso seed e `--set`, file di output da capo); poi chiama `launch(world, root, scelte start.*)` e
riprende. Una scena che non si carica o un `launch` che fallisce lasciano il menu di avvio aperto
con l'avviso. `MenuAction::Custom("start")` (dalla pausa o dai risultati) torna al menu di avvio;
il mondo resta fermo finché il `Play` successivo non lo ricostruisce. Una sessione registrata non
apre mai il menu di avvio e rifiuta `Play` e `Custom("start")` con un avviso: una registrazione è
di un solo mondo (ADR-0112), e quel mondo è la scena della riga di comando, quindi
`ferro replay <registrazione> --scene <scena>` la riproduce.

**Risultati.** Dopo il tick in cui `session_ended` è vero (e dopo `output`), se il gioco ha
`ui/results.ron` la sessione lo apre come menu radice: niente tick, Esc non fa nulla (come
sull'avvio), `Play` gioca di nuovo con le stesse scelte, `Custom("start")` torna all'avvio, `Quit`
esce. Il mondo resta quello della sessione finita: la schermata legge le statistiche dal gioco
(`hud_values`) e il file scritto (`run.saved_file`).

**Pausa.** Esc apre `pause` come prima; `Back` sulla radice della pausa riprende, sulla radice
dell'avvio o dei risultati non fa nulla.

**Sensibilità e inversione dalla partita dopo.** Un cambio di `settings.sensitivity`,
`settings.sensitivity_cs2` o `settings.invert_y` cambia `PlayerSettings` (e il file del giocatore,
ADR-0177) ma non le `LookSettings` del mondo: valgono dal prossimo mondo costruito (il `Play`
dopo, una ricostruzione). Così una registrazione non si ferma mai per un cambio dal menu
(ADR-0052) e un replay non dipende da quando il giocatore ha aperto il menu; è la regola di
ADR-0174 ("vale dalla sessione dopo"), che sostituisce l'applicazione immediata di ADR-0112.
FOV, mirino, volume, frame cap e vsync restano immediati (presentazione, non stato simulato).

**Mirino del giocatore.** `PlayerSettings::crosshair` (se c'è) sostituisce lo stile di ogni
mirino dell'HUD (`Screen::set_crosshair_style`): al caricamento, a ogni ricarica della schermata e
a ogni cambio dal menu.

**Chiavi nuove del runner.**

| Chiave | Valore |
|--------|--------|
| `settings.sensitivity_cs2` | la sensibilità in unità di CS2 (0,022° per count × valore); `settings.sensitivity` resta in unità di Valorant |
| `settings.invert_y` | booleano |
| `settings.fov_horizontal` | il FOV orizzontale a 16:9, in gradi (cambia quello verticale) |
| `settings.crosshair_color` | `"#RRGGBB"` (testo) |
| `settings.crosshair_thickness`, `_length`, `_gap` | numeri, pixel di riferimento |
| `settings.crosshair_dot`, `settings.crosshair_outline` | booleani |
| `run.saved`, `run.saved_file` | un file del gioco è stato scritto; il suo percorso |
| `start.*` | le scelte del menu di avvio |

Una sensibilità scelta dal menu si arrotonda a tre decimali e si scrive nell'unità del cursore
usato (`Valorant(0.35)`, `Cs2(1.1)`): il file del giocatore resta leggibile.

## Alternative considerate

- **Campi nuovi in `Game`**: espliciti, ma rompono i letterali di sei crate (anche fuori da questa
  onda) e il modello di `ferro new`; gli agganci nel builder si aggiungono dove il gioco registra
  già tutto il resto.
- **Un solo aggancio "dopo ogni tick"** che scrive file e decide i risultati: il runner non saprebbe
  quando aprire la schermata dei risultati né chiamarlo alla fine; due agganci piccoli dicono cosa
  succede.
- **Il gioco che scrive i file da sé** con il percorso dato dal runner: errori di I/O sparsi nei
  giochi e nomi che possono sovrascrivere; restituire i byte lascia nomi e scrittura al runner.
- **Ora locale nei nomi**: servirebbe una crate per il fuso orario; l'ora UTC con la data basta a
  ordinare e distinguere i file.
- **Scelte dell'avvio come scene** (una scena per ogni coppia drill-preset): venticinque file di
  sole differenze; **come `--set`**: un `--set` cambia un campo, il preset è un file intero.
- **Avvio applicato anche alle sessioni registrate**: `ferro replay` costruisce il mondo dalla sola
  scena, e la registrazione divergerebbe dal primo tick; una sessione registrata gioca la scena
  della riga di comando.
- **Sensibilità applicata subito fuori dalle registrazioni**: due regole diverse a seconda di come
  è partita la partita; quella di ADR-0174 è una sola.

## Conseguenze

- `ferro_app`: modulo `hooks` (`GameHooks`, `LiveSettings`, `GameFile`, `OutputReason`,
  `write_game_files`, `utc_stamp`), `AppBuilder::hooks_mut`, `App::hooks`, `Game::hooks`,
  `Game::live_settings`; nella sessione `SessionOptions::{start_menu, started_at, overrides,
  settings_file}`, `SessionReport::game_files`, `PlayerSettings` con sensibilità come
  `SensitivitySetting`, inversione e mirino, `SettingsOverrides`, `PlayerSettings::for_game`.
- `ferro run` apre il menu di avvio del gioco (`--no-start-menu` lo salta), `ferro record` no; i
  test che cambiavano la sensibilità per fermare una registrazione la cambiano ora con un sistema
  del gioco.
- Richieste: `ferro sim --out` e `ferro scenario --out` possono chiamare `output` alla fine e dopo i
  tick in cui `session_ended` è vero, con `hooks::write_game_files`; `ferro replay` e gli scenari
  non conoscono le scelte del menu di avvio (servirebbe un `--launch` o un campo dello scenario).
- Test senza finestra (`crates/ferro_app/tests/session.rs`, `session_hooks.rs` e unitari): agganci
  registrati e letti senza app, impostazioni del gioco sotto il file e la riga di comando, ordine
  delle chiavi, menu di avvio (scena e scelte, `Play` con e senza ricostruzione, avvio che fallisce,
  sessione registrata), risultati e file scritti con nomi unici, ritorno all'avvio, sensibilità che
  vale dal mondo dopo, mirino del giocatore sull'HUD.
