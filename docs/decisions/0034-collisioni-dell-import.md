# ADR-0034: Forme di collisione generate dall'import

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M7 (fase 2: pipeline)
- Precisata da: [ADR-0130](0130-file-di-collisione-nella-fisica.md) (formato spostato in `ferro_core`, letto dalla fisica con il componente `CollisionFile`)

## Contesto

Il design (§7) chiede collisioni per profilo: nessuna per le armi in prima persona, hitbox dal
prefab per i personaggi, convessa per i prop, convex decomposition (VHACD di parry) per i prop
grandi, trimesh per gli statici grandi. Le forme le legge `ferro_physics`, che sta nello
stesso strato di `ferro_assets` e non può dipenderne (ADR-0005): serve un formato su file.

## Decisione

- Un file RON accanto al modello, `<nome>.collision.ron`, nello spazio dell'oggetto (lo stesso
  del LOD0: metri, +Y in alto, pivot alla base):

  ```ron
  CollisionAsset(
      shapes: [
          ConvexHull(points: [(0.0, 0.0, 0.0), (0.5, 0.0, 0.0), ...]),
          TriMesh(vertices: [(0.0, 0.0, 0.0), ...], indices: [(0, 1, 2), ...]),
      ],
  )
  ```

  Più forme si sommano (un compound); `deny_unknown_fields`, JSON Schema generato.
- Per profilo:
  - `hero_weapon` e `character`: nessun file (per i personaggi le hitbox sono nel prefab,
    ADR-0007);
  - `prop`: un `ConvexHull` dei vertici del LOD più semplice (pochi punti, stessa forma);
  - `prop_large`: VHACD di parry3d sul LOD0 (risoluzione 64, concavità 0,01, al massimo 16
    parti), un `ConvexHull` per parte, con i punti della mesh originale;
  - `architecture`: un `TriMesh` del LOD0 con i vertici saldati per posizione.
- parry3d con `enhanced-determinism` (la stessa istanza di Rapier): stesso input, stessi punti
  su ogni piattaforma. Il VHACD gira con `beta = 0`: la preferenza per gli assi di rivoluzione
  usa autovalori che glamx calcola con `acos`/`cos` della libreria standard, i cui ultimi bit
  cambiano tra MSVC e glibc (verificato: con `beta` di default le parti differivano tra
  Windows e Linux). Anche il convex hull di parry parte da autovettori calcolati così, che
  però scelgono solo il simplesso iniziale e quindi l'ordine in cui i punti si trovano, non
  l'insieme dei punti: per questo i punti di ogni `ConvexHull` (anche le parti del VHACD) si
  scrivono in ordine canonico (x, poi y, poi z, ordine totale IEEE), e i byte del file non
  dipendono più da come l'inviluppo è stato costruito. Resta il rischio, molto minore, che un
  punto quasi complanare entri nell'inviluppo su una piattaforma e non sull'altra: il test di
  determinismo confronta gli hash su Windows e Linux; da segnalare a monte.
- Una mesh piatta (un poster, un'insegna) non ha volume per una collisione convessa: con
  `convex_hull` o `convex_decomposition` l'import fallisce con una diagnostica sul campo
  `profiles.<profilo>.collision` che propone `tri_mesh` o `none` in `content/import.ron`, o un
  altro profilo.

## Alternative considerate

- Forme nel GLB (estensione `KHR_physics_rigid_bodies`, ancora bozza): non letta da nessuno
  dei nostri strumenti.
- Primitive semplici (box, capsule) stimate dal profilo: approssimano peggio i prop generati;
  restano possibili a mano nel prefab.
- Tipo condiviso in `ferro_core`: è la sistemazione giusta a lungo termine, ma `ferro_core`
  non è di questa crate; per ora il contratto è il formato del file.

## Conseguenze

- `ferro_physics` legge `CollisionAsset` (o una struct identica) e crea un collider convesso
  per ogni `ConvexHull` e un collider trimesh per ogni `TriMesh`.
- Richiesta all'integrazione: spostare `CollisionAsset` in `ferro_core` quando la fisica lo
  usa, così il formato ha un solo proprietario.
