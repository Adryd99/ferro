# ADR-0092: Ripristino di un mondo da snapshot e differenze tra snapshot

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M2
- Precisata da: [ADR-0097](0097-giochi-e-app-da-file-di-scena.md) (`App::restore`: tick rate,
  prossimo tick, seed e hook di ripristino)

## Contesto

La DoD di M2 vuole che lo stato di una scena si scarichi in JSON e si ricarichi identico, e che
la simulazione ripresa dal mondo ricaricato dia gli stessi hash per tick dell'originale
(`ferro inspect` poi `ferro sim --from`). ADR-0011 fissa lo snapshot (allocatore, entità,
contatore degli eventi, risorse) e annuncia che il ricaricamento "ricostruisce anche allocatore
e contatore degli eventi", senza dire cosa succede a ciò che non è nello snapshot, né come si
riportano gli errori. `ferro diff` e il test kit (per spiegare dove due esecuzioni divergono)
vogliono le differenze strutturali tra due snapshot, che il design (§9) nomina soltanto.

## Decisione

**Ripristino** (`World::restore(&snapshot)`): sostituisce lo stato simulato del mondo con quello
dello snapshot. Le registrazioni (tipi per nome) restano quelle del mondo: chi ripristina
costruisce prima il mondo con gli stessi tipi registrati (in M2 l'app del gioco).

- **Allocatore**: stesso numero di slot, stesse entità vive con indice e generazione, stessa
  free list nello stesso ordine; gli slot morti che non sono nella free list sono ritirati
  (ADR-0010). I prossimi spawn ricevono quindi gli stessi handle del mondo originale.
- **Entità**: nome (`Name`, dal campo `name`) e componenti per nome attraverso il registro
  (`insert_json`: campi sconosciuti e tipi sbagliati sono errori). `Name` tra i `components` è
  un errore: va nel campo `name`.
- **Risorse registrate**: quelle dello snapshot sostituiscono le attuali; quelle registrate ma
  assenti dallo snapshot si rimuovono. Le risorse **non registrate** (configurazione, cache,
  backend) restano: non sono stato. Quelle che derivano dai componenti si ricostruiscono negli
  hook di ripristino dell'app (`AppBuilder::add_restore`, ADR-0097).
- **Contatore degli eventi** = `next_event_seq`; le code degli eventi si svuotano (i tipi
  restano); il command buffer si svuota. Il ripristino **non invia** `Spawned`/`Despawned`: non
  è gameplay, e il contatore deve restare quello dello snapshot.
- I componenti non registrati delle entità sostituite si perdono (dati visivi o cache,
  ADR-0007: chi li usa li ricostruisce).
- **Atomico**: tutto si costruisce su un mondo di appoggio con lo stesso registro; se qualcosa
  fallisce il mondo resta com'era. Gli errori (`SnapshotError`) nominano entità (handle e nome),
  componente e campo (`entities[3].components.Health.current` nella diagnostica), oppure la
  risorsa, oppure cosa non torna nell'allocatore.
- **Proprietà**: per uno snapshot prodotto da `snapshot()` con le stesse registrazioni,
  `restore(s)` seguito da `snapshot()` dà gli stessi byte canonici e lo stesso hash.

**File**: `Snapshot::from_json` legge qualsiasi JSON valido dello snapshot (canonico o
indentato) con riga e colonna negli errori; `Snapshot::load(path)` legge un file;
`to_pretty_json()` scrive la forma indentata (chiavi ordinate, `\n`, a capo finale) per i file
destinati a essere letti.

**Differenze** (`Snapshot::diff(&other)` → `SnapshotDiff`): un elenco di `Change`, ciascuno con
`scope` (`allocator`, `entity` con `entity` e `name`, `next_event_seq`, `resource`), un percorso
(ADR-0093) e i valori `before`/`after` (assente = la cosa non esiste da quella parte; `null` è un
valore).

- Le entità si abbinano per **handle** (indice e generazione): un despawn seguito da uno spawn
  nello stesso slot sono due entità diverse. Un'entità presente da una sola parte è un solo
  cambiamento con percorso vuoto e l'entità intera come valore.
- Per le entità il percorso parte dal nome del componente (`Health.current`,
  `Transform.translation[1]`; `Name` per il nome), come in `--set` e nelle espressioni
  (ADR-0071); per le risorse dal nome della risorsa (`WorldRng.streams.ai`); per l'allocatore è
  `free` o `slots`.
- I valori si confrontano ricorsivamente: oggetti chiave per chiave, array della stessa lunghezza
  elemento per elemento; un array che cambia lunghezza è un solo cambiamento con i due array.
- **Ordine**: quello delle chiavi canoniche dello snapshot (allocatore, entità per handle,
  contatore degli eventi, risorse per nome), dentro un'entità prima `Name` e poi i componenti
  per nome, dentro un valore le chiavi in ordine di byte e gli indici in ordine. Lo stesso paio di
  snapshot dà sempre lo stesso elenco, su ogni piattaforma.
- `Display` scrive una riga per cambiamento con i valori in JSON canonico; il JSON
  (`serde`) è la forma per `ferro diff --json`.

## Alternative considerate

- Ripristino in loco senza mondo di appoggio: un errore a metà lascerebbe un mondo misto.
- Rimuovere anche le risorse non registrate: si perderebbero configurazione e backend che lo
  snapshot non può ricreare.
- Inviare `Spawned` per le entità ripristinate: cambierebbe il contatore degli eventi e il log
  rispetto all'esecuzione originale.
- Abbinare le entità per nome: le entità senza nome resterebbero fuori, e il riuso degli slot
  (che decide i prossimi handle) non si vedrebbe.
- Differenze tra array con un algoritmo di allineamento (LCS): più leggibili per le liste
  lunghe, ma più complesse; gli array dello stato sono quasi sempre vettori di lunghezza fissa.

## Conseguenze

- `ferro_app` ripristina un'app da snapshot (tick coerente con `SimTime`) per `ferro sim
  --from`; `ferro inspect` scrive lo snapshot con `to_pretty_json()`; `ferro diff` stampa
  `SnapshotDiff`.
- Il test kit può spiegare la prima divergenza di un test di determinismo con `diff`.
- ADR-0011 riceve la riga "Precisata da: ADR-0092".
