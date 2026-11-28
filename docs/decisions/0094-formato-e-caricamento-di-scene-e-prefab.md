# ADR-0094: Formato e caricamento di scene e prefab

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M2

## Contesto

Il design (§5) mostra un file di scena e un prefab e fissa due regole: ogni riferimento è un
percorso sotto `content/` (i riferimenti rotti sono errori di validazione) e gli `overrides`
cambiano solo i campi indicati. ADR-0091 legge valori e override dei componenti attraverso il
registro, ADR-0093 dà `ContentRoot`, `SourceMap` e `RonSlice`, ADR-0090 i nomi gerarchici. Restano
da fissare: la forma esatta dei file, la trasformazione scritta a mano, la composizione di
prefab, `components` e `overrides`, i nomi dei figli, l'ordine di spawn (decide gli handle delle
entità, quindi l'hash), quali errori si cercano e dove puntano, e cosa restituisce il
caricatore. La DoD di M2 vuole errori di validazione con file, riga, colonna e campo.

## Decisione

**Scena** (`Scene(...)`): `seed: Option<u64>`, `style: Option<AssetPath>`, `environment:
Option<Environment>` (ADR-0096) ed `entities: [...]`. **Entità**: `(name, prefab, transform,
components, overrides, children)`. `name` è obbligatorio ed è **un solo segmento**
(`[A-Za-z_][A-Za-z0-9_]*`, al più 64 caratteri, ADR-0090): la gerarchia si scrive solo con
`children`. `prefab: Option<AssetPath>` senza `#etichetta`; `components` e `overrides` sono mappe
nome del componente → valore RON. **Prefab** (`Prefab(components: {...}, children: [...])`): i
figli hanno la stessa forma delle entità di scena (anche con `prefab` e `overrides`). Tutti i campi
salvo `name` sono facoltativi; i campi sconosciuti sono errori.

**Trasformazione scritta a mano** (`transform`): `pos: (x, y, z)`, `yaw_deg`, `pitch_deg`,
`roll_deg`, oppure `rotation: (x, y, z, w)`, e `scale` come numero (uniforme) o `(x, y, z)`; gli
interi valgono dove si aspetta un float (`pos: (0, 0, 0)`). Gli angoli sono in gradi e si
compongono così, solo quelli scritti: `q = q_yaw · q_pitch · q_roll`, cioè yaw attorno a +Y
(0 guarda verso −Z, positivo gira da −Z verso −X come `Transform::from_yaw_degrees`), poi pitch
attorno all'asse X dell'entità (positivo guarda in alto), poi roll attorno al suo asse Z
(positivo inclina l'alto verso −X). `rotation` insieme a un angolo è l'errore "rotazione data due
volte" (sul campo `rotation`); il quaternione si normalizza, quello nullo o non finito è un
errore, come ogni valore non finito. Seni e coseni solo da glam con `libm`. Ogni entità caricata da
file riceve un `Transform` (identità se manca `transform`), sempre in spazio mondo (ADR-0095).

**Composizione dei componenti** di un'entità, in quest'ordine:

1. i componenti del prefab, già risolti (i suoi figli diventano figli dell'entità);
2. `components` aggiunge componenti; uno che il prefab ha già è un errore che rimanda a
   `overrides`;
3. `overrides` cambia componenti presenti dopo 1 e 2 (per campi, ADR-0091); un override di un
   componente assente è un errore che rimanda a `components`.

`Name`, `Transform` e `Attachment` non si scrivono in `components` né in `overrides`: vengono da
`name`, `transform` e `children`.

**Figli**: entità separate con nome `<genitore>/<figlio>` e un `Attachment` (ADR-0095); prima i
figli del prefab nel suo ordine, poi i `children` dell'entità. I nomi dei fratelli sono unici
(per costruzione lo sono quindi anche i nomi completi). Modificare dalla scena un figlio del
prefab non è previsto in v1: lo stesso nome è un nome duplicato.

**Ordine di spawn**: l'ordine del file, in profondità (un'entità, poi i suoi figli
ricorsivamente): stessi file, stessi handle, stesso hash. Lo spawn avviene dopo il caricamento
completo: un file con errori non crea nulla.

**Prefab**: una cache per percorso (`BTreeMap`) per caricamento; ogni prefab si legge e si
controlla una volta sola, quindi i suoi errori si riportano una volta, nel suo file, e le istanze
ne copiano il risultato. Un prefab che compare di nuovo mentre si carica (direttamente o tramite
i figli) è un ciclo: errore sul riferimento che lo chiude, con la catena
`prefabs/a.ron -> prefabs/b.ron -> prefabs/a.ron`.

**Riferimenti**: devono esistere sotto la cartella dei contenuti, maiuscole comprese
(`ContentRoot`, ADR-0093): `style` e i percorsi di `environment`, `prefab`, ogni `AssetPath` dei
valori dei componenti (trovati dallo schema, `Registry::asset_paths`) e dei materiali (ADR-0096).
L'errore punta alla stringa del riferimento, con un "did you mean". Un valore ereditato dal prefab
si controlla una volta nel file del prefab; uno scritto in una scena o in un override dove è
scritto.

**Diagnostica**: il caricatore riporta tutti i problemi insieme. Un errore di sintassi o di forma
del documento ferma quel file (RON non può proseguire); altrimenti ogni entità, componente,
override e riferimento si controlla per conto suo e si continua. Dove puntano: nome di componente
sconosciuto → la chiave (con "did you mean" ed elenco dei componenti scrivibili); componente o
override doppio → la seconda chiave; valori e campi degli override → la posizione data da RON
(ADR-0091); file mancante o con altre maiuscole → la stringa del riferimento; nome non valido o
duplicato → la stringa del nome, e per i duplicati il messaggio cita la posizione del primo; ciclo
→ il riferimento al prefab; rotazione doppia → `rotation`. L'elenco è ordinato per file, riga e
colonna (ordinamento stabile).

**Risultato**: `load_scene(root, registry, scena)` restituisce `SceneData` (entità in ordine di
spawn con nome completo, indice del genitore, trasformazione locale e del mondo, componenti nella
forma JSON del registro; seed, stile, ambiente, materiali letti e dipendenze per la ricarica,
ADR-0098) oppure `LoadError` con tutte le diagnostiche. Il caricamento richiede solo il registro,
non un mondo: si fa prima di costruire l'app.

## Alternative considerate

- Una sola struct tipizzata per tutto il file: il primo errore ferma tutto il resto.
- Nomi facoltativi: un'entità senza nome non si cita da scenari, CLI e `--set`; il nome costa poco.
- Nomi gerarchici scritti a mano (`bot_1/weapon` in cima alla scena): due modi per dire la stessa
  cosa e collisioni con i nomi generati per i figli.
- Figli come lista dentro un componente del genitore: query, fisica e renderer dovrebbero
  trattarli a parte; come entità separate sono entità come le altre.
- Angoli in radianti o ordine XYZ: chi scrive una scena FPS pensa in gradi e in yaw/pitch/roll.
- Override dei figli del prefab dalla scena (per nome): il trainer non ne ha bisogno; si potrà
  aggiungere riusando `children` con lo stesso nome.
- Errori non ordinati (ordine di scoperta): mescolano file diversi; ordinati si leggono come quelli
  di un compilatore.

## Conseguenze

- `ferro validate` e `ferro schema scene|prefab` usano gli stessi tipi e lo stesso caricatore.
- Per un nome usato due volte la diagnostica è una sola (sul secondo), con l'altra posizione nel
  messaggio: `Diagnostic` ha una posizione sola.
- I prefab e la scena del design §5 si leggono come sono scritti (test).
