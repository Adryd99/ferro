# ADR-0011: Registro di reflection, snapshot e hash dello stato

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M1

## Contesto

Il design (§4, §9) vuole un registro di reflection che conosca nome, serializzatore e schema
di ogni componente, uno snapshot JSON dello stato e un hash dello stato a ogni tick
("componenti serializzati in ordine di entità") per il test di determinismo. Non fissa cosa
entra nello snapshot (le risorse?), il formato canonico dei byte su cui si calcola l'hash,
né come si scrivono i float. ADR-0007 dice già che lo stato hashato contiene solo ciò che è
simulazione.

## Decisione

**Registro.** `World::register::<T>()` (componenti `Serialize + DeserializeOwned +
JsonSchema`), `register_resource::<R>()` e `register_event::<E>()` registrano nome, tipo,
conversione JSON e JSON Schema (schemars 1.x). Nomi duplicati tra tipi diversi sono un
errore; registrare due volte lo stesso tipo non fa nulla. **Lo stato simulato è ciò che è
registrato**: componenti e risorse non registrati (dati visivi, cache, metriche) non entrano
né nello snapshot né nell'hash (ADR-0007).

**API per nome.** `insert_json`, `get_json`, `remove_by_name`, `has_component`,
`set_field(entity, "Health.current", valore)` (percorso con campi separati da `.` e indici
numerici o `[n]` per gli array: legge il JSON del componente, sostituisce il campo, lo
deserializza di nuovo; un campo opzionale assente nel JSON è accettato se sopravvive al
giro, altrimenti è un nome sconosciuto), `resource_json`/`insert_resource_json`/
`set_resource_field`, e nel registro `names()`, `schema(nome)` e gli equivalenti per risorse
ed eventi. Gli errori (`EcsError`) nominano il
componente, il campo (percorso trovato con `serde_path_to_error`), il tipo atteso (messaggio
di serde) e, per nomi o campi sconosciuti, l'elenco di quelli validi; diventano
`Diagnostic` con `field`, `expected` e `found`.

**JSON dei valori.** Ogni valore passa dal testo di `serde_json` e viene riletto come
`serde_json::Value` (con la feature `float_roundtrip`): un `f32` appare nella sua forma più
corta (`0.1`, non `0.10000000149011612`) e si rilegge identico. NaN e infiniti diventano
`null` (come in `serde_json`).

**Snapshot.** `World::snapshot()` restituisce
`{"entities": [{"id": "0v0", "name": "bot_1", "components": {"Health": {...}}}], "resources": {"WorldRng": {...}}}`:
entità vive in ordine di `(index, generation)`, componenti registrati in ordine di nome,
`Name` come campo `name` (non ripetuto tra i componenti), **risorse registrate incluse** (RNG e
tempo fanno parte dello stato), eventi e command buffer esclusi (sono transitori e finiscono
nel log eventi).

**JSON canonico.** Nessuno spazio; chiavi degli oggetti ordinate per byte a ogni livello;
numeri come li scrive `serde_json`; stringhe con escape minimo (`\"`, `\\`, `\n`, `\r`, `\t`,
`\b`, `\f`, altri controlli `\u00xx`), il resto in UTF-8. Non dipende dall'ordine dei campi
nelle struct né dalla feature `preserve_order` di `serde_json`.

**Hash.** `state_hash()` = XXH3-64 (seed 0) dei byte del JSON canonico dello snapshot, cioè
`Snapshot::hash()`; si scrive come 16 cifre esadecimali minuscole (`ferro_core::Hash64`),
anche in JSON, perché un `u64` non entra esatto in un numero JavaScript.

## Alternative considerate

- Hash dei byte in memoria o di un formato binario (bincode): illeggibile e dipendente dal
  layout; lo snapshot JSON serve comunque a `inspect` e `diff`.
- `std::hash::Hasher`: non garantito stabile tra versioni di Rust né tra piattaforme.
- Escludere le risorse: lo stato dell'RNG non sarebbe verificato e uno stato ricaricato non
  continuerebbe identico.
- `serde_json::to_value` diretto: più veloce, ma allarga gli `f32` a `f64` e rende lo
  snapshot illeggibile per l'agente.

## Conseguenze

- Il costo dell'hash è una serializzazione JSON per componente registrato a tick:
  accettabile per migliaia di componenti; i giochi registrano solo componenti di simulazione.
- Un test fissa i byte canonici e l'hash di un mondo di prova: cambiarli è un cambiamento
  del formato e richiede un nuovo ADR.
- `ferro inspect`/`diff` (M2) usano lo stesso snapshot; il ricaricamento da snapshot è di M2.
