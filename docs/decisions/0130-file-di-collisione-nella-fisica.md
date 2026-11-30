# ADR-0130: File di collisione nella fisica — formato in `ferro_core`, componente `CollisionFile`

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M7
- Precisata da: [ADR-0211](0211-arresto-con-motivo-e-file-di-collisione.md) (`CollisionFiles` in `Game::scene_app_with`, regola del `ReloadPlan`)

## Contesto

ADR-0034 fa scrivere all'import un `<nome>.collision.ron` accanto al modello (`ConvexHull` e
`TriMesh` nello spazio dell'oggetto) e chiede di spostare il formato in `ferro_core` quando la
fisica lo usa: `ferro_physics` e `ferro_assets` stanno nello stesso strato e non si conoscono
(ADR-0005). ADR-0042 dà a ogni entità **un** `Collider` e tiene la scala del `Transform` fuori
dalla fisica, con le dimensioni scritte nelle forme. Restano da decidere: dove vive il formato,
come un'entità usa un file di collisione, come e quando il file si legge (i sistemi sono
`fn(&mut World)` e il mondo non conosce la cartella dei contenuti), l'ordine e gli id dei
collider, i problemi, la scala, i conflitti con `Collider` e `CharacterController`, la ricarica a
caldo e il ripristino da snapshot.

## Decisione

**Formato in `ferro_core`** (`ferro_core::collision`): `CollisionAsset { shapes }`,
`CollisionShape::ConvexHull { points }` e `CollisionShape::TriMesh { vertices, indices }`,
`COLLISION_SUFFIX` (`.collision.ron`), `from_ron` (con `RonSlice`: errori con file, riga, colonna e
percorso del campo, `shapes[2].points`) e `to_ron` (fine riga LF e a capo finale). Il testo RON è
quello di ADR-0034, byte per byte; `ferro_assets` lo riesporta e tiene la generazione delle forme
(`pipeline::collision::generate`).

**Componente `CollisionFile`** (`ferro_physics`, registrato da `ecs::register`, quindi stato
simulato): `CollisionFile(collision: "processed/props/crate.collision.ron")`, con `friction`
(default 0,5), `restitution` (0) e `sensor` (false) come `Collider`. Con un `Transform` fa
dell'entità un corpo come un `Collider`: statico senza `RigidBody`, nel layer `World` senza
`CollisionLayers`.

- **Un collider per forma, nell'ordine del file**: il collider di indice *i* è la forma *i*
  (`RayHit::collider`, `user_data = id | i << 64`, ADR-0040). `ConvexHull` → collider convesso
  (l'inviluppo di parry dei punti), `TriMesh` → collider trimesh. Stesso file, stessi collider
  con gli stessi indici in ogni esecuzione e dopo un ripristino.
- **Un'entità ha una sola fonte di collider**: `Collider` e `CollisionFile` insieme sono un
  problema dell'entità, perché gli indici dei collider non sarebbero più quelli del file. Come
  ogni componente che non si può applicare (ADR-0042), l'entità resta senza corpo o con quello
  che aveva finché uno dei due non sparisce; lo stesso vale per una scala non valida e per un file
  illeggibile. Un mondo ripristinato in quello stato, ricostruito dai soli componenti, non ha
  corpo: come per un `Collider` non valido, la differenza dura quanto il problema, che è nel log.
  Un `CharacterController` vince su entrambi, come già su `Collider` (ADR-0040).
- **La scala del `Transform` si applica alle forme del file**: il file descrive il modello nello
  spazio dell'oggetto, e la scala che ingrandisce il modello disegnato deve ingrandire anche le sue
  collisioni. I punti si scalano asse per asse nello spazio dell'entità, prima della posa del corpo
  (traslazione e rotazione), che è esatto per inviluppi e trimesh. Ogni asse deve essere finito e
  positivo, altrimenti è un problema sul campo `Transform.scale`; una scala cambiata ricostruisce i
  collider. Le forme di `Collider` restano con le dimensioni scritte (ADR-0042 non cambia per loro).

**Lettura dei file.** La risorsa `CollisionFiles` (non registrata: deriva dai contenuti, non entra
in snapshot né hash) tiene la `ContentRoot` che l'app le dà (`CollisionFiles::new(root)`) e i file
letti, per percorso. Il primo `physics_sync` che incontra un percorso legge il file attraverso la
`ContentRoot` (maiuscole esatte, ADR-0093), lo interpreta e lo controlla, e tiene il risultato,
forme o problemi, per tutta la vita del mondo: ogni tick e ogni corpo dello stesso file vedono la
stessa versione, quindi un file che cambia o compare a metà esecuzione non cambia la simulazione.
Leggere un contenuto non è una fonte di non determinismo (stessi file, stesse forme), a differenza
di orologio e ambiente vietati da CLAUDE.md. `ecs::register` inserisce una `CollisionFiles` vuota
(senza cartella) se manca; un'entità con `CollisionFile` in un mondo senza cartella ha un problema
che dice di inserire `CollisionFiles::new(content_root)`. `CollisionFiles::insert` aggiunge le
forme di un file costruito in codice (test, contenuti `builtin:`); se sostituisce le forme di un
percorso già usato, i corpi le prendono al `physics_sync` successivo, perché la sincronizzazione
confronta anche le forme (lo stesso `Arc` della cache, quindi senza costo), come un mondo
ricostruito con le forme nuove.

**Cartella data dopo la costruzione.** Un'app che riceve la cartella dei contenuti quando il
mondo è già costruito (e il suo `PhysicsWorld` già ricostruito una volta senza cartella) inserisce
`CollisionFiles::new(root)` e chiama di nuovo `ecs::rebuild`: i corpi esistono prima del tick
successivo, come dopo un ripristino. Perché la prima ricostruzione non lasci un avviso falso,
`rebuild` non scrive nel log: i problemi che trova sono subito in `PhysicsWorld::issues()` e li
scrive il `physics_sync` successivo, se sono ancora aperti (al tick 0 dopo la costruzione, al
primo tick dopo un ripristino).

**Controlli** (`CollisionShapes::from_ron`, gli stessi di `ferro validate` sui `*.collision.ron`):
almeno una forma; `ConvexHull` con almeno 4 punti finiti e volume (l'inviluppo si prova una volta,
alla lettura del file; i collider di ogni corpo si costruiscono poi dalle forme già controllate,
scalate); `TriMesh` con vertici finiti, almeno un triangolo e indici validi. Ogni
problema ha file, riga, colonna e campo (`shapes[1].indices[4]`). Un pezzo più grande di
`MAX_PRECISE_SIZE` è un warning, come per `Collider` (ADR-0040), scritto nel log alla lettura.

**Problemi nell'ECS** (ADR-0042): un file che non si legge o non passa i controlli è un
`PhysicsIssue` di ogni entità che lo usa, con l'errore `PhysicsError::CollisionFile` (le
diagnostiche del file) e il campo `CollisionFile.collision`; va nel log una volta, quando compare.
Il risultato della lettura resta in `CollisionFiles`, quindi riprovare a ogni tick costa una
ricerca e non rilegge il disco.

**Ricarica e ripristino.** Un `*.collision.ron` cambiato è contenuto simulato: con la politica di
ADR-0098 si ricostruisce il mondo, come per scene e prefab (una `CollisionFiles` nuova rilegge i
file). `World::restore` lascia com'è la `CollisionFiles` (risorsa non registrata, ADR-0092), quindi
`ecs::rebuild` ritrova le stesse forme senza rileggere; un mondo nuovo le rilegge al primo
`physics_sync`.

## Alternative considerate

- **Forme scritte nel componente** (il file risolto al caricamento della scena in una lista di
  `Collider`): snapshot con migliaia di punti, il legame con il file perso e un file cambiato che
  richiede comunque di ricaricare la scena.
- **Leggere tutti i file all'avvio dell'app**, come i suoni (ADR-0063): o tutti i
  `*.collision.ron` della cartella (anche quelli che nessuno usa) o una scansione delle entità che
  non vede i prefab creati durante la partita; la lettura al primo uso copre entrambi i casi.
- **Scala ignorata come per `Collider`**: un prop scalato nella scena colliderebbe con la forma
  del modello importato, diversa da quella disegnata, senza nessun errore. **Scala vietata** (un
  problema): costringerebbe a reimportare un modello per ogni dimensione.
- **`Collider` e `CollisionFile` sommati in un compound**: utile di rado (i layer sono del corpo,
  quindi niente trigger diversi) e gli indici dei collider non sarebbero più quelli del file.
- **Rileggere un file fallito a ogni tick**: costo sul disco a ogni tick e una simulazione che
  cambia se il file compare a metà esecuzione.
- **Invalidazione di un singolo file nella cache**: inutile con la politica di ricarica di
  ADR-0098, che per i contenuti simulati ricostruisce il mondo.
- **`rebuild` che scrive nel log** (la prima versione): la ricostruzione fatta da `ferro_app`
  alla costruzione dell'app, ancora senza cartella, scriveva a ogni esecuzione della CLI un
  avviso falso per ogni entità con `CollisionFile`, con un'istruzione già eseguita. **Tacere solo
  il problema della cartella mancante**: un caso speciale nel codice dei problemi, e la stessa
  ricostruzione doppia per avere i corpi al tick 0.
- **Costruire l'app nella CLI con la risorsa già inserita**: vorrebbe dire copiare
  `Game::scene_app_with` (con la preparazione dell'input, privata di `ferro_app`); è la richiesta
  per `ferro_app`.

## Conseguenze

- `ferro_core` ha il modulo `collision`; `ferro_assets::pipeline` riesporta `CollisionAsset`,
  `CollisionShape` e `COLLISION_SUFFIX`.
- `ferro_physics` ha `CollisionFile`, `CollisionShapes`, `CollisionFiles` e
  `PhysicsError::CollisionFile`; dipende da `ferro_scene` solo nei test (strato 2).
- Richieste all'integrazione (`ferro_app`): inserire `CollisionFiles::new(root)` con la cartella
  dei contenuti del gioco (o quella di `--content`) in `Game::scene_app_with` **prima** di
  `AppBuilder::build`, accanto al motore audio, e trattare un `*.collision.ron` cambiato come
  scene e prefab nel `ReloadPlan`. Nel frattempo `ferro_cli` la inserisce nelle app che costruisce
  da una scena (`ferro sim`, `inspect`, `query`, `replay`) subito dopo la costruzione e ricostruisce
  il mondo fisico (paragrafo "Cartella data dopo la costruzione"): il gameplay del tick 0 vede i
  corpi, un'esecuzione nuova coincide con una ripristinata dal suo primo snapshot e nessun avviso
  sulla cartella mancante finisce nel log. Con la richiesta accolta la ricostruzione della CLI
  diventa superflua (e innocua).
- ADR-0034 e ADR-0042 ricevono la riga "Precisata da: ADR-0130".
