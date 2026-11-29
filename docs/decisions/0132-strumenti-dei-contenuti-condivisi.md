# ADR-0132: Strumenti dei contenuti di `ferro_core` in asset, audio, UI e input

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M7

## Contesto

ADR-0093 ha messo in `ferro_core` la `ContentRoot` (percorsi con le maiuscole esatte su ogni
sistema), `SourceMap` e `RonSlice` (posizioni e percorsi dei campi nel testo RON) e `suggest`
(il "did you mean"), e ha lasciato a un'integrazione successiva le copie private nate prima:
la `ContentRoot` di `ferro_assets`, `files.rs` e `locate.rs` di `ferro_audio`, `source.rs` di
`ferro_ui`, `locate.rs` e `suggest.rs` di `ferro_input`. Il report di M2 chiede che gli errori
di sintassi di input e UI nominino il percorso del campo e non il nome del tipo (`InputDecl`,
`Anchor`). Le API pubbliche di audio, UI e input non cambiano; `ferro_assets` deve invece
cambiare la sua `ContentRoot` e quindi i suoi errori. Restano da fissare: gli errori di
`ferro_assets`, la scrittura nei contenuti (la `ContentRoot` di `ferro_core` legge soltanto) e i
messaggi che cambiano.

## Decisione

**`ferro_assets`**

- `ferro_assets::ContentRoot` è la `ContentRoot` di `ferro_core`, riesportata (chi costruisce
  una `AssetDb` non ha bisogno di un secondo import). Il modulo `root`, la sua `FileListing` e
  `walk_files` spariscono: al loro posto `ContentRoot::list`, che salta le voci nascoste e i
  link a cartelle. La lettura segue le cartelle con le maiuscole esatte, invece di confrontare il
  percorso canonico dopo una lettura riuscita (che su Linux dava solo "non trovato").
- `AssetError::Content(ContentError)` sostituisce `NotFound`, `CaseMismatch` e `NotUtf8`. I
  messaggi sono quelli di ADR-0093: percorso relativo alla cartella dei contenuti, "did you mean"
  anche per i nomi vicini (`textures/wal.png` → `textures/wall.png`), nessun percorso assoluto
  del disco, quindi gli stessi testi su ogni macchina. `AssetError::Io` resta per le scritture.
  Per `ferro import` un `Unreadable` è un errore `io`, come prima un `Io` in lettura.
- **Scrittura**: `write_content(root, asset, bytes)` crea le cartelle mancanti e scrive il file,
  come il vecchio `ContentRoot::write`. La `ContentRoot` comune resta di sola lettura: scrivere
  nei contenuti serve oggi solo alla pipeline di import (output, manifest, sorgenti copiati in
  `raw/`).
- `stage_source`: un file di `raw/` che esiste già con altre maiuscole è un errore su ogni
  sistema (prima, su Linux, si copiava un secondo file con l'altro nome).
- `ferro_cli` passa alla pipeline la `ContentRoot` del progetto, senza una seconda radice.

**`ferro_audio`**

- I file audio si trovano con `ContentRoot::resolve`; il `found` della diagnostica di un file
  che manca è il messaggio di `ContentError` (percorso, nome su disco con altre maiuscole, "did
  you mean"). Una voce che esiste ma non è né un file né una cartella (un collegamento simbolico
  rotto) è `ContentError::Unreadable` con il motivo ("a link whose target does not exist"), non
  un file mancante: la `ContentRoot` di `ferro_core` lo dice per tutti i formati, come prima il
  solo `files.rs` di `ferro_audio`.
- `SoundDef::from_ron` legge con `RonSlice`: un errore di sintassi ha il percorso del campo
  (`volum`, prima `SoundDef.volum`). I problemi trovati dopo la lettura (validazione, file audio
  in `AudioEngine::load`) si posizionano con `RonSlice::place` sul loro percorso completo
  (`spatial.max_distance`, `files[1]`); un campo lasciato al default indica la struct che lo
  contiene (prima nessuna riga, perché si cercava solo il nome del campo nel testo).
- `SoundLibrary::load_dir` elenca `sounds/` con `ContentRoot::list`: voci nascoste e link a
  cartelle si saltano, come in `ferro validate`; un file `.ron` il cui nome non può essere un id
  resta un errore. Una cartella `Sounds/` con altre maiuscole è un errore, invece di una libreria
  vuota su Linux e di id con le maiuscole sbagliate su Windows.

**`ferro_ui`**: `parse_screen` legge con `RonSlice` (errori di sintassi con il percorso del
campo, `nodes[0].colour` e non `Rect.colour`) e posiziona gli errori semantici con
`RonSlice::place`, con la regola del valore scritto più vicino di ADR-0080. Per i campi enum
scritti in un'altra forma (`text: "ACCURACY"`) il `found` è il valore scritto nel campo
(`SourceMap::find`), non più il token nella posizione dell'errore.

**`ferro_input`**: bindings e registrazioni leggono con `RonSlice`. Il campo di un errore di
sintassi è il percorso scritto nella posizione dell'errore (`bindings[3].input` per
`Key(KeyW)`), non più il nome del tipo né l'ultimo campo scritto prima dell'errore (ADR-0050). I
problemi trovati dopo la lettura si posizionano sul loro percorso (`bindings[5].scale`,
`frames[2].presses[0].at`), non più sull'n-esimo campo con lo stesso nome; un campo non scritto
indica la struct che lo contiene. Le chiavi delle mappe che non sono identificatori si scrivono
tra virgolette (`frames[0].axes["Move Forward"]`, ADR-0093). I suggerimenti vengono da
`ferro_core::suggest` (lo stesso algoritmo), il dialetto RON di scrittura da
`ferro_core::ron_options`.

## Alternative considerate

- **Un metodo `write` nella `ContentRoot` di `ferro_core`**: servirebbe solo alla pipeline, e
  una radice di sola lettura non può scrivere per sbaglio nei contenuti di un gioco.
- **Un tratto di estensione** (`root.write(...)` dopo `use ferro_assets::ContentWrite`): le
  chiamate resterebbero uguali, ma un metodo che esiste solo importando un tratto è meno
  esplicito di una funzione.
- **Tenere le varianti di `AssetError` traducendo `ContentError`**: due testi per lo stesso
  errore e una traduzione da mantenere, con il percorso assoluto che cambia da macchina a
  macchina.
- **Il token nella posizione dell'errore come `found` della UI**: richiederebbe di esporre i
  token dello scanner di `ferro_core`; il valore scritto nel campo dice la stessa cosa.

## Conseguenze

- Ogni formato di contenuto segue le stesse regole per maiuscole, posizioni, percorsi dei campi
  e suggerimenti; le copie private spariscono.
- I test che fissavano i vecchi testi (`SoundDef.volum`, "file not found in the content folder",
  "on disk, which differs in letter case") controllano i nuovi.
- ADR-0030, ADR-0050, ADR-0060, ADR-0080 e ADR-0093 ricevono la riga "Precisata da: ADR-0132".
