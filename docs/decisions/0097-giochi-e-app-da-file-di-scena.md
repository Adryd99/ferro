# ADR-0097: Giochi e app costruite da file di scena

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M2
- Precisata da: [ADR-0140](0140-sottosistemi-nelle-app-dei-giochi.md) (fisica, input e audio in `Game::builder`, `Game::scene_app_with` con le opzioni dei sottosistemi, controlli dell'engine sullo snapshot in `App::restore`)

## Contesto

Il design (§3) dice che un gioco è una crate che registra componenti e sistemi propri e punta a
una cartella di contenuti, e che la CLI collega i giochi (ADR-0005). In M1 le scene erano solo in
codice (`builtin:<nome>`, ADR-0014). In M2 `ferro sim`, `inspect`, `query` e `validate` devono
costruire un'app da un file di scena del gioco, con il seed della scena (vince `--seed`), e
ripartire da uno snapshot (`ferro sim --from`) con gli stessi hash per tick dell'esecuzione
originale (DoD).

## Decisione

**`Game`** (`ferro_app`): `name`, `description`, `content_dir` (di default
`concat!(env!("CARGO_MANIFEST_DIR"), "/content")` della crate del gioco; la CLI lo sostituisce con
`--content`) e `setup: fn(&mut AppBuilder)`, che registra componenti, risorse, eventi e sistemi del
gioco. Un gioco espone una costante `GAME`.

**Ordine della configurazione** (`Game::builder`): `App::builder()` (che registra subito i tipi
dell'app: `SimTime`, `WorldRng`, `Spawned`, `Despawned`, così `AppBuilder::registry` è completo
prima di `build`), poi i contenuti dell'engine (`ferro_scene::register` e il sistema
`propagate_transforms` in testa a `PostUpdate`, ADR-0095, ADR-0096), poi `setup` del gioco.

**App da scena** (`Game::scene_app(root, scena, seed)`): carica e controlla la scena con il registro
del builder (tutti gli errori prima di creare l'app, ADR-0094), applica il seed (quello del
`setup` < quello della scena < `seed` passato, cioè `--seed`), aggiunge la funzione di avvio
`scene` che crea entità e risorse e costruisce l'app. Restituisce l'app e la `SceneData` (dipendenze
per la ricarica, materiali per il renderer). Le scene `builtin:` restano le demo dell'engine
costruite come in M1; `SceneId::parse` distingue `builtin:<nome>` da un percorso di scena.

**Ripristino** (`App::restore(&snapshot)`): richiede `SimTime` e `WorldRng` nello snapshot e lo
stesso tick rate dell'app (altrimenti errore e app intatta), poi `World::restore` (atomico,
ADR-0092), fissa l'inizio degli eventi del prossimo tick a `next_event_seq` e prende il seed da
`WorldRng`. Il prossimo tick è `SimTime.tick` dello snapshot: dallo stato al tick N si riprende con
il tick N + 1, come l'esecuzione originale. L'app da ripristinare si costruisce con la stessa
scena (stessi sistemi e registrazioni); entità e risorse della scena vengono sostituite.

**Hook di ripristino** (`AppBuilder::add_restore(nome, fn(&mut World))`): lo stato che lo snapshot
non contiene (risorse non registrate, ADR-0092: il mondo di un backend come `PhysicsWorld` di
ADR-0042, cache) dopo `World::restore` descrive ancora l'app di prima. Chi lo possiede registra
un hook che lo ricostruisce dai componenti ripristinati (la fisica: `ferro_physics::ecs::rebuild`);
`App::restore` esegue gli hook dopo un ripristino riuscito, prima del tick successivo, nell'ordine
di registrazione (`App::restore_hooks` li elenca). I nomi seguono la regola dei sistemi e sono
unici fra gli hook (errori di `build`). Un hook non cambia lo stato simulato: se dopo un hook
l'hash dello stato è diverso da quello appena ripristinato (componenti o risorse registrate,
contatore degli eventi) o il command buffer non è vuoto, `restore` va in panic con il nome
dell'hook, come un sistema `Extract` che cambia lo stato (ADR-0013). Così `ferro sim --from`,
generico sul gioco, ricostruisce i backend senza conoscerli.

## Alternative considerate

- Registrare i tipi dell'app solo in `build` (M1): il registro prima di `build` non li conosce, e
  `ferro schema` dovrebbe costruire l'app (eseguendo le funzioni di avvio) per elencarli.
- Contenuti dell'engine registrati dal gioco: ogni gioco dovrebbe ricordarsi di farlo, e l'ordine
  di `propagate_transforms` dipenderebbe dal gioco.
- Caricare la scena dentro la funzione di avvio: gli errori diventerebbero un `EcsError` solo, senza
  posizioni.
- `ferro sim --from` senza scena (solo il gioco): non saprebbe quali sistemi di una scena `builtin:`
  far girare; costruire l'app dalla stessa scena vale per entrambi i tipi.
- Backend ricostruiti dal loro primo sistema del tick (pigri) invece che da un hook: la fisica
  nascerebbe dopo il gameplay di quel tick e divergerebbe (misurato in ADR-0042); e la CLI non
  può chiamare `rebuild` di ogni sottosistema perché non conosce i sottosistemi del gioco.
- Hook senza controllo dello stato: un hook che scrivesse un componente romperebbe in silenzio
  `restore(s).snapshot() == s` e gli hash per tick; il controllo costa due hash per hook, solo al
  ripristino.

## Conseguenze

- `games/angle_trainer` espone `GAME`; `ferro_cli` lo collega con una dipendenza di percorso e
  sceglie il gioco con `--game` (unico per ora).
- Chi collega la fisica all'app (onda successiva, ADR-0042) aggiunge
  `add_restore("physics_rebuild", ferro_physics::ecs::rebuild)` accanto ai suoi sistemi.
- Le scene `builtin:` non ricevono i contenuti dell'engine né i componenti di un gioco: i loro hash
  di M1 non cambiano.
- Le code degli eventi non sono nello snapshot (ADR-0011): uno snapshot preso subito dopo il
  caricamento, prima del tick 0, non porta con sé gli `Spawned` delle funzioni di avvio, che
  l'esecuzione originale vede nel tick 0. Stato e hash coincidono a ogni tick; il log eventi del
  tick 0 no, e un sistema che reagisse a `Spawned` nel tick 0 divergerebbe (oggi nessuno lo fa).
  Da uno snapshot dopo il tick N non si perde nulla: gli eventi del tick N sono già nel log.
