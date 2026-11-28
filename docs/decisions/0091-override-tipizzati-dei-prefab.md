# ADR-0091: Override tipizzati dei prefab e lettura dei componenti da RON

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M2

## Contesto

Il design (§5) scrive i componenti di scene e prefab per nome, con valori RON
(`"MeshRenderer": (mesh: ..., material: ...)`), e gli override di un'istanza di prefab
(`overrides: { "BotBrain": (reaction_ms: 220, peek: Wide) }`) che "sovrascrivono solo i campi
indicati". I tipi dei componenti si conoscono solo a runtime, dal registro (ADR-0011), e il
caricatore (`ferro_scene`) non conosce i componenti del gioco. Serve quindi un modo, per nome,
di leggere un valore RON con il tipo vero del componente (varianti come `Wide`, interi per i
float, `IMPLICIT_SOME`) e di applicare un override parziale con lo stesso rigore: un campo
sbagliato è un errore con posizione ed elenco dei campi validi. Le altre onde aggiungono
componenti adesso con `#[derive(Component)]`: nessun derive esistente può smettere di
compilare, qualunque sia il tipo dei suoi campi.

La prima idea (il compito la suggeriva) era un tipo parziale generato dal derive: ogni campo
`Option<T>`, `deny_unknown_fields`, e un controllo nel punto di espansione (autoref
specialization) per generarlo solo se i tipi dei campi sono serializzabili. In prova il
controllo non regge: un campo il cui `Deserialize` dipende da una durata (`&'static str`, o un
alias di tipo che la nasconde) non fa scartare il ramo ma dà un errore di compilazione ("not
general enough"), perché i vincoli sulle durate si verificano dopo la scelta del metodo. Un
derive di un'altra onda potrebbe quindi smettere di compilare.

## Decisione

**Il derive non cambia.** Tutto il lavoro sta nel registro, che per ogni componente registrato
(`C: Serialize + DeserializeOwned + JsonSchema`, già richiesto da `World::register`) conserva
due funzioni senza tipo:

- `Registry::component_from_ron(nome, &RonSlice)`: legge il valore completo come `C` e
  restituisce la sua forma JSON del registro (quella di `insert_json`, `get_json` e degli
  snapshot). Gli errori hanno file, riga e colonna nel file intero e il percorso completo del
  campo (ADR-0093). Un nome sconosciuto dà l'elenco dei componenti registrati e un "did you
  mean".
- `Registry::override_from_ron(nome, &valore_attuale, &RonSlice)`: applica un override alla
  forma JSON attuale e restituisce la nuova forma JSON.

**Override per campi.** Se lo schema del componente è una struct con campi con nome (un oggetto
con `properties`), il valore attuale è un oggetto e l'override è scritto come struct
(`(reaction_ms: 220, peek: Wide)` o `BotBrain(...)`; `()` non cambia nulla), il componente si
**ricostruisce con il suo stesso `Deserialize`** da una mappa i cui campi elencati arrivano dal
loro testo RON (un `ron::Deserializer` per campo, con le opzioni dei contenuti) e gli altri dal
JSON attuale. Quindi:

- ogni campo elencato è letto con il suo tipo vero e con tutti gli attributi serde del
  componente (`rename`, `rename_all`, `default`, `with`, `deserialize_with`, ...); un `Option`
  si azzera con `campo: None`;
- un valore annidato si sostituisce **per intero** (`head: (radius: 0.2)` sostituisce tutta la
  `head`, che quindi deve essere completa): non si fondono i livelli interni;
- gli errori di un campo elencato puntano al campo nel file (posizione dello span di RON dentro
  il testo del campo); quelli del componente intero (una validazione `try_from`) al valore
  dell'override con il percorso dato da `serde_path_to_error`;
- prima di ricostruire si controllano: la sintassi RON dell'override intero, il nome della
  struct se scritto (quello del componente o il nome serde del tipo), i campi scritti due volte
  (posizione del secondo) e i campi sconosciuti (sotto).

Ogni altro caso (struct tuple o unitarie, enum, mappe, valori scritti in un'altra forma) è un
**valore intero**: l'override si legge come `component_from_ron` e sostituisce quello del
prefab. `Registry::overrides_fields(nome)` dice se un componente accetta override per campi.

**Campi sconosciuti anche senza `deny_unknown_fields`** (come ADR-0011 per il JSON): i campi
delle struct scritti nel RON (a ogni livello, anche dentro liste, mappe, `Some(...)` e varianti
scritte `Burst(shots: 3)` o `Fixed(x)`) si confrontano con lo JSON Schema del componente, sia per
i valori completi sia per gli override; un campo che lo schema non dichiara è un errore alla sua
posizione, con i campi dichiarati (in ordine alfabetico) e il "did you mean". Dove lo schema non
dice quale sottoschema vale non si guarda più in profondità. Come per il JSON, un alias serde non
compare nello schema: nei file di contenuto si scrive il nome principale del campo.

**Forma JSON.** Le chiavi del valore attuale sono quelle che il componente serializza; il
registro presume, come già ADR-0011, che serializzazione e deserializzazione usino gli stessi
nomi. Un campo che la serializzazione salta sempre (`skip_serializing`) non sopravvive a un
override.

## Alternative considerate

- Tipo parziale generato dal derive (descritto nel contesto): non compila per ogni tipo di
  campo; inoltre ignorerebbe `with`/`deserialize_with` e richiederebbe di copiare a mano gli
  attributi serde del contenitore.
- Fusione profonda (JSON merge patch): ambigua per array ed enum, e il design dice "solo i
  campi indicati".
- Override non tipizzati (`ron::Value` convertito in JSON e fuso): perde i nomi delle varianti
  e le posizioni, e gli errori arriverebbero solo all'inserimento.
- Un tipo associato `Partial` nel trait `Component`: i tipi associati con default non sono
  stabili e ogni implementazione manuale dovrebbe cambiare.

## Conseguenze

- `ferro_macros` resta com'era; `ferro_ecs` dipende da `ron` (voce della tabella del workspace)
  per i deserializzatori dei campi.
- `ferro_scene` legge componenti e override solo attraverso questi ganci, senza conoscere i
  tipi del gioco; anche `Transform` e i componenti generici hanno override per campi.
- I test coprono gli override tipizzati, gli errori con posizione, i nomi serde, i campi `with`,
  gli `Option` azzerati, i componenti generici, i campi sconosciuti nei tipi senza
  `deny_unknown_fields`, e derive con campi non serializzabili, presi in prestito o con const
  generic (che devono compilare).
