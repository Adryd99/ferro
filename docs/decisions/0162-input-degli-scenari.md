# ADR-0162: Input degli scenari — registrazioni, script, `look_at` e sessione registrata

- Stato: Accettata
- Data: 2026-11-28
- Milestone: test kit (onda 3, secondo passo; precisa ADR-0072, ADR-0160 e ADR-0052)
- Precisata da: [ADR-0200](0200-screenshot-degli-scenari.md) (l'occhio di `look_at` prova prima il figlio con `Camera`)

## Contesto

ADR-0072 fissa l'input di uno scenario: `Recording("recordings/<nome>.input.ron")` oppure
`Script([...])` con passi `(tick, look_at, action, hold_ticks)`, dove `look_at: "bot_1/head"` è
un'entità con una parte facoltativa (entità figlia o hitbox) e `action` un'azione del gioco.
ADR-0160 rifiutava ogni input finché il collegamento di ADR-0140 non fosse arrivato in `main`; ora
c'è (`EngineInput::Replay`, `EngineInput::Custom`, `game_bindings`, `event_lines`). ADR-0052
abbozzava gli scenari così: "installano uno `ScriptedInput` come replay; un `look_at` scrive
`ViewAngles` fra due tick". Restano da decidere: come un passo diventa l'input di un tick, verso
quale punto e da dove guarda `look_at` (un bersaglio può muoversi), cosa succede quando un passo
non si può applicare, quali controlli precedono l'esecuzione, e come un'esecuzione scriptata resta
riproducibile con il formato delle registrazioni.

## Decisione

**Registrazione.** Il file si legge dalla cartella dei contenuti (`Replay::parse`: diagnostiche
con riga e campo), si confronta con i binding del gioco (`game_bindings`, `Replay::check`: gli
errori fermano, l'hash dei binding diverso resta un avviso) e si riproduce con
`EngineInput::Replay`: l'app gira al tick rate dell'header con le sue `LookSettings` (ADR-0140),
e dopo la fine della sessione l'input resta com'era (ADR-0051). I problemi sono errori di
validazione (codice 1), come per `ferro sim --input`.

**Script come sorgente alimentata dal runner.** Uno script con passi diventa
`EngineInput::Custom`: i binding del gioco entrano nel mondo e le `LookSettings` sono quelle di
default dell'engine. La sorgente è una sola per tutta l'esecuzione e restituisce il frame che il
runner le dà fra due passi di `HeadlessRun`: prima del tick T il runner calcola il frame di T dai
passi e dallo stato alla fine di T − 1 (quello che lo schermo mostra all'inizio di T), e la fase
`Input` di T lo legge con `input_read`. Il frame contiene solo valori che l'input dal vivo può
produrre, quindi la sanificazione delle sorgenti esterne (ADR-0052) non lo cambia.

- **Azioni**: ogni `action` è un'azione dei binding del gioco. Un'azione `Button` si preme al
  tick del passo (pressione a inizio tick con il tick precedente mostrato per intero,
  `Press::new`), resta tenuta per `hold_ticks` tick e si rilascia al tick `tick + hold_ticks`; se
  quel tick è oltre la fine dell'esecuzione resta tenuta. Un'azione `Axis1` vale 1 per gli stessi
  tick, poi 0. Un'azione `Axis2` (il `Look` del mouse o uno stick) è un errore: la visuale si
  gira con `look_at`. La stessa azione non può essere tenuta da due passi insieme
  (`Scenario::validate`).
- **Bersaglio di `look_at`**: l'entità con il nome intero (`bot_1/head` è un'entità figlia,
  ADR-0090), altrimenti il nome diviso all'ultima `/` in un'entità e una hitbox dei suoi
  `Hitboxes` (il centro: la posa dell'entità applicata all'offset della hitbox, ADR-0007). Il punto
  è la traslazione del `Transform` nel mondo alla fine di T − 1.
- **Occhio**: l'entità controllata è la prima con `InputControlled` (`controlled_entity`);
  guarda dalla posizione nel mondo del suo figlio attaccato con `Eye` (il primo in ordine di
  entità, ADR-0121: dove sta la camera), altrimenti, se ha un `Hitscan`, dal suo occhio
  (`Hitscan::eye` della posa: `eye_height` sopra i piedi, dove partono i colpi, ADR-0120),
  altrimenti dalla propria posizione. Nel prefab del giocatore del trainer i due occhi
  coincidono, quindi un `Fire` dopo `look_at` parte verso il bersaglio.
- **Movimento del mouse**: yaw = atan2(−dx, −dz) e pitch = atan2(dy, distanza orizzontale), in
  gradi, con `libm` in `f64` (i count entrano nello stato simulato: stessi bit su ogni
  piattaforma); il pitch si limita a `pitch_limit`, e un bersaglio sulla verticale dell'occhio non
  cambia lo yaw. I count sono il movimento che porta la `ViewAngles` di inizio tick a quegli
  angoli con la rotazione di yaw più breve: `x = −Δyaw / gradi_per_count`, `y = (pitch −
  pitch_bersaglio) / gradi_per_count`, con il segno di `y` invertito se `invert_y`. Sono il
  `mouse` del tick e il valore dell'azione legata al mouse (`Look`): `input_look` ruota la visuale
  con essi, quindi alla fine della fase `Input` di T la visuale guarda il bersaglio ("subito").
  I count restano frazionari: le registrazioni accettano ogni count finito (ADR-0051).
- **Ordine nel tick**: i passi dello stesso tick si applicano in ordine; una pressione dopo un
  `look_at` dello stesso tick (lo stesso passo o uno successivo) ha come campione sub-tick il suo
  movimento, quindi la mira al clic (ADR-0009) è verso il bersaglio. Con più `look_at` nello stesso
  tick vale l'ultimo.

**Sessione registrata.** Il runner registra la sessione dello script (`start_recording` prima del
tick 0, `finish_recording` alla fine): `ScenarioRun::session` e, con una cartella di output,
`session.input.ron`. `ferro sim <scena> --seed <seed> --input <cartella>/session.input.ron` e uno
scenario con `Recording` della stessa sessione danno gli stessi hash tick per tick (test). Se la
registrazione si ferma (il gioco cambia `LookSettings` o binding durante l'esecuzione, ADR-0052) il
file non si scrive e il log ha un avviso: la sessione è un sottoprodotto, l'esito resta quello
delle aspettative.

**Controlli prima di eseguire**, nel runner e in `ferro validate`/`ferro scenario` (con le
posizioni nel file, ADR-0160):

- formato (`Scenario::validate`): oltre a ADR-0072, la stessa azione tenuta da due passi insieme;
- contenuti (`runner::check_input`): i binding del gioco quando l'input li usa, le azioni dei
  passi (esistono, sono `Button` o `Axis1`, con "did you mean"), la registrazione (esiste, si
  legge, è compatibile con i binding);
- scena (`runner::check_scene_input`): uno script con passi richiede un'entità controllata nella
  scena (con `InputControlled`), un `look_at` richiede che abbia `ViewAngles`, e ogni bersaglio
  deve essere nella scena (entità o entità con la hitbox) e non essere l'entità controllata o
  una sua parte (`player`, `player/eye`, un altro figlio, una sua hitbox: i nomi sotto il suo,
  ADR-0090), perché la visuale si girerebbe verso il punto da cui guarda o insieme a esso.

Gli errori sono `RunnerError::Invalid` nel runner e `validation` (codice 1) nella CLI; i problemi
dei sottosistemi che `Game::scene_app_with` trova da sé sono `RunnerError::Engine`, `validation`
salvo l'installazione della sorgente (errore del runner, codice 3).

**Durante l'esecuzione** un `look_at` che non si può applicare (nessuna entità controllata, senza
`ViewAngles` o `Transform`, bersaglio sparito, bersaglio nell'occhio) ferma l'esecuzione prima di
quel tick, con il motivo come ultimo errore (`input.Script[i]: look_at ... cannot be applied:
...`): lo scenario fallisce (codice 2), come per un panic (ADR-0160). Il `RunRecord` ha
`stopped_at` a quel tick e al posto dell'errore `unfinished` di `HeadlessRun` il motivo; `run.json`
resta quello di `ferro_app` (un'esecuzione finita prima della fine), e il log ha il motivo come
errore prima della riga di `HeadlessRun`, che dice solo dopo quanti tick è finita. I casi che la
scena mostra già (bersaglio mancante, l'entità controllata stessa) sono errori di validazione
prima di eseguire. `run_app` (app costruita da chi chiama) rifiuta gli scenari con input: l'app
non ha la sorgente dello scenario; `run` la costruisce con l'input.

**Avvisi**: gli avvisi dei controlli che non fermano l'esecuzione (del formato, come un'azione
tenuta oltre la fine; dell'input, come una registrazione fatta con altri binding) sono in
`ScenarioRun::warnings`, per chi chiama il runner dalla libreria (`run_file` nel `cargo test` di
un gioco); `ferro scenario` li mostra con le sue diagnostiche.

**Eventi**: il runner legge le righe di ogni tick con `ferro_app::event_lines`, quindi le righe
sonore (`SoundPlayed`, `SoundStopped`, `BusVolumeChanged`, con l'entità dell'emettitore) valgono
per `Event` come gli eventi del mondo.

## Alternative considerate

- `look_at` che scrive `ViewAngles` fra due tick (l'abbozzo di ADR-0052): la rotazione non sarebbe
  nei frame, quindi il replay della sessione non girerebbe la visuale, e la visuale cambierebbe
  fuori dalla fase `Input`.
- Uno `ScriptedInput` costruito prima di eseguire dallo stato dopo il caricamento: sbagliato per
  un bersaglio che si muove (un bot che sbuca) e per ogni `look_at` dopo che il giocatore si è
  mosso.
- Sostituire la risorsa `ActiveSource` a ogni tick: meno codice, ma il runner cambierebbe a ogni
  tick una risorsa dell'engine; una sorgente alimentata è una sola per l'esecuzione.
- Occhio dai figli chiamati `eye` o `camera` (il primo passo, prima che `Eye` arrivasse in
  `main`): un nome non dice dove sta la camera; il marcatore `Eye` sì, e `Hitscan::eye` è dove
  partono i colpi. Il componente `Camera` dell'onda del runtime non è ancora in `main`: quando
  arriva, il figlio con la camera potrà venire prima di `Eye`.
- Occhio sempre da `Hitscan::eye`, anche con un figlio `Eye`: in un prefab in cui i due non
  coincidono la visuale non metterebbe il bersaglio al centro dello schermo.
- Count arrotondati a interi come un mouse vero: la visuale non arriverebbe sul bersaglio.
- Un `look_at` non applicabile ignorato, o errore del runner (codice 3): darebbe esiti falsi, e a
  cambiare è il gioco, non il runner.
- `LookSettings` dalla scena: la sensibilità non cambia dove arriva la visuale, perché i count si
  calcolano con le impostazioni del mondo; quelle di default bastano e sono nella sessione.

## Conseguenze

- `ferro_testkit` dipende anche da `ferro_input`, `ferro_physics`, `ferro_scene` e `libm`
  (`ferro_audio` solo nei test); `RunnerError::Input` sparisce, arriva `RunnerError::Engine`;
  `ScenarioRun` riceve `session` e `warnings`, `runner::SESSION_INPUT` è il nome del file;
  `runner::check_input` e `runner::check_scene_input` sono i controlli che `ferro validate`
  colloca nel file. `runner::EYE_CHILDREN` (i nomi `eye` e `camera` del primo passo) non c'è
  più: l'occhio è il figlio con `Eye`.
- L'esempio con lo script è nei contenuti del trainer: `scenarios/headshot_on_course.ron` su
  `scenes/fps_course.ron` (il giocatore del prefab, con `Hitscan` e il figlio `eye` con `Eye`).
  Il giocatore si gira verso la testa di `bot_1` al tick 0 e spara al tick 16; lo scenario
  aspetta l'evento `Shot` di `player` su `bot_1` in quel tick (il test della CLI controlla anche
  la parte `head` e l'origine nell'occhio) e la sua sessione rigiocata da `ferro sim --input` e
  da uno scenario con `Recording` dà gli stessi `hashes.jsonl` byte per byte. Il fixture del
  duello dei test della CLI (`tests/data/scripted`) è stato tolto: i test di input sbagliati
  usano `scenes/fps_course.ron`, il bersaglio in movimento e la camminata restano nei test del
  runner. Hash finali fissati nel test dopo l'onda del gameplay (che aggiunge `PoseHistory` alle
  entità con `Hitboxes` o `Hitscan`), quella del runtime (l'`Environment` di ADR-0113, nello
  stato) e il trainer di M9 (il giocatore del percorso con salute e fucile, ADR-0170, cambia
  solo `headshot_on_course`): `bot_peeks_wide` `96216a766005cdc8`, `headshot_on_course`
  `1f8ea2cd7652a307`, `range_spawns` `6fed315333455d27`. Su Windows e su
  Linux (WSL, 2026-11-29) `report.json`, `events.jsonl`, `hashes.jsonl`, gli snapshot e
  `session.input.ron` dei tre esempi sono identici byte per byte. Poi gli effetti dello sparo di
  M8 (ADR-0156) e i light probe del percorso di M10 (ADR-0192) hanno cambiato ancora solo
  `headshot_on_course`: `6662a2d4fb9a1e47`, poi `f49718e79843c2b8` (2026-11-30, uguale su
  Windows e su Linux). Il trainer giocabile di M9 (l'`AudioListener` dell'occhio, ADR-0179,
  l'evidenziazione e la caduta dei bot, ADR-0180) li ha cambiati tutti e tre: dopo la sua
  integrazione in `main` (2026-11-30, con i probe del percorso) `bot_peeks_wide`
  `51c1b1f022de0a4f`, `headshot_on_course` `5c0f29269e2fef5e`, `range_spawns`
  `1f8a5cf4b7983577`, uguali su Windows e su Linux.
- Test del runner in `crates/ferro_testkit/tests/runner_input.rs`: entità, figli, hitbox e
  bersagli in movimento, uno sparo che colpisce il bersaglio in movimento dove `look_at` ha
  girato la visuale, azioni tenute e rilasciate, campione della pressione, sessione rigiocata
  con gli stessi hash, due esecuzioni identiche, controlli prima di eseguire (l'entità
  controllata e le sue parti come bersaglio comprese), avvisi restituiti, `look_at` che ferma
  l'esecuzione, righe sonore negli `Event`.
- ADR-0052, ADR-0072 e ADR-0160 ricevono la riga "Precisata da: ADR-0162".
