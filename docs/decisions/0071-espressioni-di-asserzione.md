# ADR-0071: Espressioni di asserzione degli scenari

- Stato: Accettata
- Data: 2026-11-28
- Milestone: test kit (onda 1; vale da M2)

## Contesto

Gli scenari (design §9) controllano lo stato con stringhe come `"Health.current == 0"`, e
`ferro query` filtra le entità con la stessa forma (`"Health.current < 50"`). Il design non
fissa grammatica, precedenze, tipi né il comportamento quando un componente manca. I valori
arrivano dal dump JSON del registro di reflection: `Transform` è serializzato con array
(`translation: [x, y, z]`, vedi `ferro_core::Transform`).

## Decisione

- **Grammatica** (dalla precedenza più bassa):

  ```text
  expr       = and ( "||" and )*
  and        = not ( "&&" not )*
  not        = "!" not | comparison
  comparison = primary ( ( "==" | "!=" | "<" | "<=" | ">" | ">=" ) primary )?
  primary    = literal | path | "(" expr ")"
  path       = IDENT ( "." IDENT | "[" INTEGER "]" | "[" STRING "]" )*
  literal    = NUMBER | STRING | "true" | "false" | "null"
  ```

  `!` si applica alla comparazione che segue (`!A.x == 1` è `!(A.x == 1)`): sui booleani dà lo
  stesso risultato della precedenza di Rust e sui numeri evita un errore di tipo. Le
  comparazioni non si concatenano (`0 < A.x < 1` è un errore che suggerisce `&&`).
- **Percorsi**: il primo segmento è il nome del componente, poi campi, indici di array `[n]` e
  chiavi di mappa `["chiave"]`. `.x`, `.y`, `.z`, `.w` sono alias di `[0]`..`[3]` **solo se il
  valore è un array** (un oggetto con un campo `x` usa il campo): `Transform.translation.y` e
  `Transform.translation[1]` sono la stessa cosa.
- **Letterali**: numeri (interi, decimali, esponente, `-` iniziale), stringhe tra `"` o tra `'`
  (gli apici singoli evitano gli escape dentro una stringa RON), `true`, `false`, `null`.
- **Tipi**: `==` e `!=` confrontano valori dello stesso tipo (numero, stringa, booleano) oppure
  qualsiasi valore con `null`; `<`, `<=`, `>`, `>=` solo numeri. Gli interi si confrontano
  esatti, gli altri numeri come `f64`. Array e oggetti si confrontano solo con `null`
  (`Target.pos != null` dice se un campo opzionale è impostato); in ogni altro confronto
  l'errore suggerisce un indice. `&&`, `||` e `!` vogliono booleani e cortocircuitano; un
  controllo deve produrre un booleano.
- **Errori**: colonna 1-based (in caratteri) nell'espressione, cosa ci si aspettava e cosa si è
  trovato (per `Health.current <`: ``column 17: expected a number or a path after `<`, found
  end of input``). Anche gli
  errori di valutazione portano la colonna della sottoespressione; componente, campo o indice
  mancante elencano i nomi disponibili. Un dato mancante (componente, campo o indice assente,
  oppure un passo dentro un valore `null`, cioè un `Option` non impostato) è un errore, mai
  `false`: `ferro query` può trattarlo come "non corrisponde" con `EvalError::is_missing`. Un
  campo chiesto a un numero, una stringa o un booleano è invece un errore del controllo.
- Niente aritmetica, funzioni o confronto approssimato in v1: si scrivono intervalli
  (`A.x > 0.99 && A.x < 1.01`).

## Alternative considerate

- Precedenza di `!` come in Rust: `!Health.current == 0` diventerebbe un errore di tipo senza
  vantaggi sui booleani.
- Dato mancante = `false`: nasconderebbe errori di battitura nei nomi dei campi.
- Un linguaggio esistente (JSONPath, CEL): dipendenza in più e messaggi d'errore meno adatti
  all'agente.

## Conseguenze

- `ferro_testkit::expr` è l'unico parser delle espressioni: scenari e `ferro query` usano lo
  stesso codice e gli stessi messaggi.
- `ferro validate` segnala le espressioni invalide prima di eseguire: `Scenario::parse` le
  riporta come gli altri errori di contenuto, con campo (`expect[i].check`), atteso, trovato e
  colonna del problema nel file (quella della stringa se contiene escape).
