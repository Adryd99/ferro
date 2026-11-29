# ADR-0093: Cartella dei contenuti, percorsi dei campi e posizioni nei file RON

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M2
- Precisata da: [ADR-0132](0132-strumenti-dei-contenuti-condivisi.md) (le copie private di asset, audio, UI e input passano a questi strumenti; un collegamento simbolico rotto è `Unreadable`, non un file mancante)

## Contesto

Il design (§5) vuole tutti i contenuti in RON sotto `content/`, riferimenti come percorsi
relativi a quella cartella, riferimenti rotti come errori di validazione e (principio 6) ogni
errore con file, riga, campo e cosa ci si aspettava. M2 aggiunge scene e prefab i cui valori
dei componenti sono tipizzati solo a runtime (dal registro, per nome): vanno letti un valore
alla volta dentro un file più grande, e molti errori emergono dopo il parsing (file mancante,
nome duplicato, componente sconosciuto), quando RON non dà più posizioni. Tre crate dell'onda 1
hanno già risolto pezzi del problema per conto proprio (`ferro_audio`: file con maiuscole
esatte e posizioni dei campi; `ferro_input`: indice dei campi e suggerimenti; `ferro_ui`: mappa
dei percorsi), e `ferro_assets` (branch dell'onda 1) ha una sua `ContentRoot`. Serve una sola
versione in `ferro_core`, che tutte potranno usare.

## Decisione

**`ContentRoot`** (`ferro_core::content_root`): la cartella dei contenuti di un gioco.

- `resolve(asset)` segue i segmenti del percorso leggendo le cartelle: ogni segmento deve
  coincidere **byte per byte** con un nome su disco, maiuscole comprese, **su ogni sistema**
  (Windows troverebbe `Bot.ron` anche scrivendo `bot.ron`, Linux no: così ciò che si carica sul
  PC dell'autore si carica anche in CI). L'etichetta `#mesh0` si ignora.
- Errori (`ContentError`): `WrongCase` (il file esiste con altre maiuscole: `actual` è il nome
  su disco), `NotFound` con un eventuale suggerimento (`suggestion`: un percorso esistente con un
  segmento vicino, `prefabs/bto.ron` → `prefabs/bot.ron`, anche per le cartelle), `NotAFile`
  (una cartella), `NotUtf8`, `Unreadable` (con il motivo del sistema). `to_diagnostic()` dà la
  diagnostica sul file stesso; chi ha trovato il percorso dentro un altro file la riporta alla
  posizione del riferimento.
- `exists`, `read`, `read_to_string` passano da `resolve`.
- `list(folder, extension)`: tutti i file sotto una cartella (o tutta la radice), ricorsivo,
  ordinati per percorso con separatori `/`; si saltano le voci nascoste (nome che inizia con
  `.`) e i link a cartelle (niente cicli); l'estensione si confronta senza maiuscole. I file il
  cui nome non può essere un `AssetPath` (non UTF-8, con `#` o `\`) finiscono in `skipped`, così
  `ferro validate` li può segnalare.
- `asset_path_of(file)`: il percorso di un file sotto la cartella (per gli eventi del watcher e
  i percorsi della riga di comando).

**Percorsi dei campi** (`ferro_core::field_path`): la stessa sintassi ovunque compaia un campo
(`Diagnostic::field`, differenze tra snapshot, posizioni): chiavi e indici,
`entities[2].overrides.BotBrain.peek`. Una chiave che è un identificatore
(`[A-Za-z_][A-Za-z0-9_]*`) segue un `.`; ogni altra chiave si scrive tra parentesi quadre come
stringa JSON (`streams["bot ai"]`); un indice è `[n]` (in lettura anche `.n`, come
`World::set_field`). È un sottoinsieme dei percorsi di ADR-0071.

**Posizioni nel testo RON** (`ferro_core::source_map`): `SourceMap` è uno scanner tollerante
(non fallisce mai, input malformato dà una mappa parziale, annidamento seguito fino a 128) che
conosce commenti annidati, stringhe, stringhe raw, caratteri, numeri, struct, tuple, liste,
mappe e attributi `#![...]`.

- `find(path)` dà la posizione della chiave (nome del campo o chiave della mappa) e del valore,
  e i byte del valore; `locate(path)` dà la posizione più vicina scritta (un campo lasciato al
  default punta alla sua struct); `path_at(pos)` il percorso più profondo scritto in un punto.
- `Some(x)` è trasparente (come `IMPLICIT_SOME`); un segmento che nomina la variante scritta
  (`mode.Burst.shots` su `mode: Burst(shots: 3)`) resta sullo stesso valore, così si ritrovano
  anche i percorsi in forma JSON degli errori del registro; un newtype `Nome(x)` è trasparente
  in `path_at`.
- Righe e colonne partono da 1 e le colonne contano **caratteri**, come gli errori di RON
  (`TextPos`, `LineIndex`).

**Valori dentro un file** (`ferro_core::RonSlice`): un valore RON identificato da file, testo
intero, byte e percorso del campo (`RonSlice::document` è il file intero; `RonSlice::new`
prende i byte, ad esempio da `SourceMap::find`; `RonSlice::within` un pezzo del testo stesso,
ad esempio un `&ron::value::RawValue` preso in prestito). `parse::<T>()` lo legge con le
stesse opzioni di `from_ron` (`IMPLICIT_SOME`) e ogni errore ha file, riga e colonna **nel file
intero**, il percorso completo del campo (prefisso della slice più il percorso trovato alla
posizione dell'errore, più il campo mancante per `missing field`), atteso e trovato, e un "did
you mean" per campi e varianti sconosciuti. Se lo span di RON inizia sugli spazi prima del
token, la posizione è quella del token. `place(diagnostic, campo)` posiziona un errore trovato
dopo il parsing.

**Riferimenti dentro i valori**: lo JSON Schema di `AssetPath` ha
`"format": "ferro-asset-path"` (`AssetPath::SCHEMA_FORMAT`). `Registry::asset_paths(componente,
valore)` (e `resource_asset_paths`) segue lo schema del tipo e restituisce ogni stringa che è un
percorso di asset, con il suo percorso di campo (`layers[1].texture`, `mesh.File`), anche dentro
`Option`, liste, mappe e varianti: un componente nuovo ottiene il controllo dei riferimenti senza
codice in più. Dove lo schema non dice quale sottoschema vale non si guarda più in profondità.

**Suggerimenti** (`ferro_core::suggest`): il candidato più vicino per distanza di edit (con
scambio di due caratteri adiacenti, senza maiuscole ASCII), entro 1 modifica fino a 4 caratteri
e 2 oltre; a parità vince il primo candidato, la corrispondenza esatta non è un suggerimento. È
lo stesso algoritmo di `ferro_input`.

`from_ron` non cambia (campo `Struct.campo` dai nomi dei tipi): chi vuole i percorsi usa
`RonSlice::document(file, testo).parse()`.

## Alternative considerate

- `exists()` di `std` più un controllo delle maiuscole con `canonicalize` (come in
  `ferro_assets`): su Linux un file con altre maiuscole risulta solo "mancante" e i due sistemi
  danno errori diversi; leggere le cartelle dà lo stesso risultato ovunque.
- Una cache delle cartelle lette: più veloce con molti riferimenti, ma va invalidata a ogni
  ricarica a caldo; per i contenuti del trainer (decine di file) non serve.
- Parser RON con span di ogni nodo al posto di `serde`: duplicherebbe RON; lo scanner serve
  solo a trovare posizioni e pezzi, la lettura tipizzata resta a `ron`.
- Percorsi dei campi con i nomi dei tipi (`Health.max`, come gli errori di RON): ambigui quando
  lo stesso tipo compare più volte in un file.
- Un campo `suggestion` in `Diagnostic`: cambierebbe una struct pubblica usata da tutte le
  crate; il suggerimento va nel messaggio.

## Conseguenze

- `ferro_scene` (scene, prefab, materiali) e `ferro validate` usano solo questi strumenti.
- Le copie private di `ferro_audio` (`files.rs`, `locate.rs`), `ferro_input` (`locate.rs`,
  `suggest.rs`), `ferro_ui` (`source.rs`) e la `ContentRoot` di `ferro_assets` possono passare a
  `ferro_core` in un'integrazione successiva (richiesta all'integratore), senza cambiare i loro
  messaggi se non per il formato dei percorsi.
- Un test fissa le posizioni sui testi di scena e prefab del design §5; un test sulle maiuscole
  gira sia su Windows sia su Linux (WSL).
