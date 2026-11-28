# ADR-0011: Registro di reflection, snapshot e hash dello stato

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M1
- Precisata da: [ADR-0092](0092-ripristino-e-differenze-snapshot.md) (ripristino da snapshot e differenze)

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
deserializza di nuovo; i campi intermedi devono esistere nel JSON, l'ultimo può mancare se è
un campo opzionale omesso o una nuova chiave di una mappa), `resource_json`/
`insert_resource_json`/`set_resource_field`, e nel registro `names()`, `schema(nome)` e gli
equivalenti per risorse ed eventi. Gli errori (`EcsError`) nominano il componente, il campo
(percorso trovato con `serde_path_to_error`), il tipo atteso (messaggio di serde) e, per nomi
o campi sconosciuti, l'elenco di quelli validi; diventano `Diagnostic` con `field`,
`expected` e `found`.

**Campi sconosciuti.** Serde ignora i campi che non conosce, salvo con
`#[serde(deny_unknown_fields)]`: senza un controllo, un errore di battitura
(`Transform.tranlation`) passerebbe in silenzio. Prima di deserializzare, `insert_json`,
`set_field` e le versioni per le risorse confrontano ogni chiave del JSON, a ogni livello, con
lo **JSON Schema del tipo** (generato una volta alla registrazione): una chiave che lo schema
non dichiara è `NoSuchField` con l'elenco dei campi dichiarati (anche quelli omessi quando
valgono il default), anche per un valore `null`. Il controllo segue `$ref`, `properties`,
`additionalProperties`, `items`, `prefixItems` e `allOf`/`anyOf`/`oneOf`; un oggetto è chiuso
quando lo schema elenca `properties` e non ammette proprietà aggiuntive, aperto per mappe,
campi `flatten` di mappe e `serde_json::Value`; dove lo schema non dice quale sottoschema vale
(lo stesso campo in due varianti di un enum `untagged`) non guarda più in profondità invece
di indovinare. `ferro_core::Transform` ha comunque `deny_unknown_fields`, perché gli stessi
errori arrivino anche dai file RON.

**JSON dei valori.** Ogni valore passa dal testo di `serde_json` e viene riletto come
`serde_json::Value` (con la feature `float_roundtrip`): un `f32` appare nella sua forma più
corta (`0.1`, non `0.10000000149011612`) e si rilegge identico. NaN e infiniti diventano
`null` (come in `serde_json`).

**Snapshot.** `World::snapshot()` restituisce

```json
{"allocator": {"free": ["5v3", "2v1"], "slots": 40},
 "entities": [{"id": "0v0", "name": "bot_1", "components": {"Health": {...}}}],
 "next_event_seq": 3700,
 "resources": {"WorldRng": {...}}}
```

- `entities`: entità vive in ordine di `(index, generation)`, componenti registrati in ordine
  di nome, `Name` come campo `name` (non ripetuto tra i componenti);
- `resources`: **risorse registrate incluse** (RNG e tempo fanno parte dello stato);
- `allocator`: gli handle che i prossimi spawn riusano, nell'ordine FIFO della free list
  (indice e generazione successiva), e il numero di slot mai usati (da lì partono gli slot
  nuovi; uno slot morto che non è in `free` è ritirato);
- `next_event_seq`: il numero di sequenza del prossimo evento (`World::event_seq`).

Allocatore e contatore degli eventi decidono cosa il mondo restituirà dopo (handle dei
prossimi spawn, `seq` del log eventi): senza di loro due mondi con lo stesso hash potrebbero
divergere al primo spawn (despawn degli stessi due slot in ordine diverso). Con loro,
**stesso hash vuol dire stesso futuro**, e uno stato ricaricato da snapshot (M2) continua
identico. Code di eventi e command buffer restano esclusi: sono transitori (fra due tick le
code hanno solo gli eventi già scritti nel log) e il command buffer è vuoto dopo `Commands`.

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
- Escludere allocatore e contatore degli eventi (prima versione di questo ADR): hash uguali
  non garantivano stati uguali; aggiungerli dopo avrebbe cambiato tutti gli hash fissati
  quando le altre onde già ne dipendono.
- Allocatore come array di generazioni per slot: ridondante con gli id delle entità vive e
  più lungo; la free list ordinata più il numero di slot bastano a ricostruirlo.
- Solo `deny_unknown_fields` per i campi sconosciuti: non si può imporre a ogni componente, e
  i componenti senza (o con `flatten`) perderebbero i campi sbagliati in silenzio.
- `serde_json::to_value` diretto: più veloce, ma allarga gli `f32` a `f64` e rende lo
  snapshot illeggibile per l'agente.

## Conseguenze

- Il costo dell'hash è una serializzazione JSON per componente registrato a tick:
  accettabile per migliaia di componenti; i giochi registrano solo componenti di simulazione.
- Un test fissa i byte canonici e l'hash di un mondo di prova (`bb216ecf7a6643f8`, con una
  free list non vuota e un evento inviato): cambiarli è un cambiamento del formato e richiede
  un nuovo ADR.
- `ferro inspect`/`diff` (M2) usano lo stesso snapshot; il ricaricamento da snapshot è di M2
  e ricostruisce anche allocatore e contatore degli eventi.
- Un alias serde (`#[serde(alias)]`) non compare nello schema: chi lo usa per un componente
  deve scrivere il nome principale nei valori JSON.
