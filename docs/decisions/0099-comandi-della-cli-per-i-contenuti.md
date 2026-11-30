# ADR-0099: Comandi della CLI per scene e contenuti (M2)

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M2
- Precisata da: [ADR-0131](0131-comandi-della-cli-per-gli-asset.md) (`ferro validate` su `*.meta.ron`, `*.collision.ron` e `import.ron`, con i budget; i tre formati in `ferro schema`)
- Precisata da: [ADR-0140](0140-sottosistemi-nelle-app-dei-giochi.md) (`ferro sim --input`, `--ticks` facoltativo con una registrazione)
- Precisata da: [ADR-0204](0204-validazione-dei-file-di-stile.md) (i file di `style/` si validano
  con `Style::parse` e la loro LUT; formato `style` in `ferro schema`)
- Precisata da: [ADR-0210](0210-modalita-live.md) (`--set` in `ferro_app::assign`, condiviso con `state.set` della modalità live)

## Contesto

Il design (§9, §11 M2) chiede `ferro validate`, `ferro schema [tipo]`, `ferro inspect <scena>
--tick N [--entity nome]`, `ferro query <scena> --tick N "<espressione>"`, `ferro diff a.json
b.json` e l'opzione comune `--set Componente.campo=valore`; la DoD vuole che lo stato di una
scena da file si scarichi in JSON e si ricarichi identico (`ferro inspect` poi `ferro sim
--from`). ADR-0002 fissa l'envelope e i codici di uscita, ADR-0014 i file di `ferro sim`, ADR-0097
giochi e app da scena, ADR-0092 ripristino e differenze, ADR-0071 e ADR-0072 espressioni e scenari.
Restano da fissare: come la CLI sceglie gioco e cartella, la sintassi di `--set`, cosa scrivono e
stampano i comandi, quali file controlla `validate`, i nomi dei tipi di `schema` e il codice di
uscita di `diff` quando gli snapshot differiscono.

## Decisione

**Gioco e cartella.** Opzioni globali `--game <nome>` (default: l'unico gioco collegato, oggi
`angle_trainer`; con più giochi diventa obbligatoria) e `--content <cartella>`, che sostituisce la
cartella dei contenuti del gioco (deve esistere: altrimenti `not_found`). I percorsi di scene e
file sulla riga di comando sono percorsi di contenuto (`scenes/range_a.ron`); si accetta anche un
percorso del file system che cade dentro la cartella dei contenuti
(`games/angle_trainer/content/scenes/range_a.ron`).

**Scene.** `builtin:<nome>` resta la demo in codice di M1 (gioco e cartella non contano);
altrimenti è un file di scena del gioco (`Game::scene_app`). Un file che non esiste è `not_found`
con il "did you mean" e l'elenco delle scene `builtin:`; una scena con problemi è un errore
`validation` con tutte le diagnostiche. `sim`, `inspect` e `query` accettano `--seed` (vince sul seed
della scena) e `--set`.

**`--set [entità:]Percorso=valore`**, ripetibile, applicato dopo il caricamento (o dopo il
ripristino con `--from`) nell'ordine della riga di comando:

- `bot_1:BotBrain.reaction_ms=180`: il campo del componente di quell'entità (`World::set_field`);
- senza entità, se il primo segmento è una risorsa registrata: il campo della risorsa
  (`Environment.sun.intensity=3`); se è un componente: lo stesso campo su **ogni** entità che ha il
  componente, in ordine di entità (errore se nessuna lo ha);
- il valore è JSON (`200`, `[0, 1, 0]`, `true`, `null`); un testo che non è JSON è una stringa,
  così le varianti si scrivono nude (`BotBrain.peek=Hold`);
- `:` separa l'entità solo prima del primo `.` o `[`; gli errori (`usage`) citano l'assegnamento,
  elencano campi, entità, componenti o risorse validi e suggeriscono il nome più vicino.

**`ferro sim <scena>`** con un file di scena funziona come con una scena `builtin:`.
`--from <snapshot.json>` costruisce l'app dalla stessa scena, la ripristina (`App::restore`) e
**prosegue** per `--ticks` tick: dallo stato al tick N esegue i tick N + 1 … N + `ticks`, e
`hashes.jsonl` riporta i tick assoluti, confrontabili riga per riga con l'esecuzione diretta. Il
seed viene dallo snapshot: `--seed` insieme a `--from` è un errore di riga di comando. Ogni
esecuzione con cartella di output (`ferro_app::run_headless`) scrive anche **`snapshot.json`**:
lo stato alla fine (`Snapshot::to_pretty_json`, lo stesso formato di `inspect`; per un'esecuzione
fermata, lo stato dove si è fermata). Come `events.jsonl` e `hashes.jsonl` è identico byte per byte
fra due esecuzioni con gli stessi ingressi, e `ferro diff` confronta direttamente due esecuzioni.
Il file vecchio si cancella all'inizio di ogni esecuzione.

**`ferro inspect <scena> [--tick N] [--entity NOME] [--out FILE]`.** Senza `--tick` lo stato subito
dopo il caricamento (prima del tick 0); con `--tick N` lo stato al tick N di ADR-0072 (dopo la fase
`Commands` del tick N: si eseguono N + 1 tick, con le stesse regole di `run_headless`). Stampa lo
snapshot indentato, o solo l'entità con `--entity` (`not_found` con suggerimento se manca). `--out`
scrive sempre lo snapshot **intero** (anche con `--entity`), che `ferro sim --from` e `ferro diff`
accettano; senza `--entity` l'uscita umana diventa allora una riga di riepilogo. Con `--json`,
`data` ha `scene`, `tick` (`null` = dopo il caricamento), `next_tick`, `hash`, `entities` (numero),
`out`, e `snapshot` oppure `entity` (lo snapshot manca con `--out`: è nel file).

**`ferro query <scena> [--tick N] "<espressione>"`.** Stesso stato di `inspect`; l'espressione
(ADR-0071) si valuta sull'oggetto dei componenti di ogni entità, in ordine di entità. Un dato
mancante (`EvalError::is_missing`) vuol dire "non corrisponde", e così un confronto d'ordine (`<`,
`<=`, `>`, `>=`) con `null`, cioè con un `Option` non impostato: `Health.current < 50` non trova
un bot a vita piena invece di fallire. Ogni altro errore di valutazione, come un errore di
sintassi, ferma il comando con `validation` (codice 1), il messaggio con la colonna e una
diagnostica con `column` (per la sintassi anche `expected` e `found`). Risultato: per ogni entità che corrisponde
nome, handle e valori dei percorsi usati (`Expr::path_values`); con `--json` anche `paths` e
`count`.

**`ferro diff a.json b.json [--check]`** legge due snapshot (`Snapshot::load`, file di `inspect` o
`snapshot.json` di `sim`) e stampa `SnapshotDiff` (una riga per cambiamento e il numero dei
cambiamenti, oppure che sono identici); con `--json` `data` ha `identical`, `count` e `changes`. Esce con 0 sia se sono identici sia se
differiscono: è uno strumento di ispezione. Con `--check` due snapshot diversi sono un controllo
fallito: codice 2, envelope di fallimento (`error.kind: "test_failed"`, messaggio con il numero di
differenze e la prima) e in più `data` con le differenze, come `git diff --exit-code`.

**`ferro validate [percorsi...]`** controlla ogni file `.ron` della cartella dei contenuti (o i file
e le cartelle indicati), in ordine di percorso:

| File | Controllo |
|------|-----------|
| `Scene(...)`, `Prefab(...)`, `Material(...)` ovunque; in `scenes/`, `prefabs/`, `materials/` ogni altro file, anche con un altro nome di struct (`Scen(...)`) o senza valore | `ferro_scene` (`ContentKind::check`: riferimenti, prefab, override); un nome sbagliato o un file vuoto è l'errore di RON nella sua posizione |
| `input/bindings.ron` | `ferro_input::Bindings::from_ron` |
| `*.input.ron` | `ferro_input::InputRecording::from_ron` |
| `sounds/**/*.ron` | `ferro_audio::SoundLibrary::load_dir` e `AudioEngine::null(..).load` (anche i file audio) |
| `ui/**/*.ron` | `ferro_ui::parse_screen` |
| `scenarios/**/*.ron` | `Scenario::parse` e `validate` (posizioni dal percorso del campo), la registrazione esiste, la scena si carica e ogni entità nominata dalle aspettative (`At.entity`, `Event.entity`, `Event.by`) esiste nella scena |

Un altro file RON (per esempio `style/*.ron`, il cui formato è del renderer, M4) è un **warning**
"not validated"; così un nome di file che non può essere un percorso di contenuto e un file non RON
indicato a mano. Un file di `scenes/`, `prefabs/` o `materials/` invece si controlla sempre col
formato della sua cartella: `validate` non può passare un file che `sim` non carica. Un percorso
indicato che non esiste è un errore con il "did you mean". Un separatore finale non conta
(`scenes/`, come lo completa la shell), e la cartella dei contenuti stessa (il suo percorso, o `.`
dentro di essa) vale come nessun percorso: tutti i file. Le
diagnostiche si ordinano per file, riga e colonna e quelle identiche (lo stesso prefab controllato da
solo e attraverso la scena) compaiono una volta. Uscita umana: una riga `file:riga:colonna:
severità: messaggio` per diagnostica e un riepilogo; su stdout se non ci sono errori, altrimenti
su stderr (è un fallimento). Con `--json` il successo ha in `data` i file (`file`, `format`,
`errors`, `warnings`), i totali e le diagnostiche (i warning); il fallimento è l'errore
`validation` con `diagnostics`. Codice 1 se c'è almeno un errore, 0 altrimenti.

**`ferro schema [tipo]`**: senza argomento elenca i tipi, con un tipo stampa il suo JSON Schema
(indentato; con `--json` in `data.schema`). Nomi: i formati `scene`, `prefab`, `material`,
`bindings`, `input_recording`, `sound`, `screen`, `scenario` e `snapshot` (il file di `inspect`),
poi i componenti, le risorse e gli eventi registrati dal gioco con il loro nome (`Health`,
`Environment`, `Spawned`), cercati in quest'ordine. Un tipo sconosciuto è `not_found` con il
suggerimento e l'elenco.

**Envelope.** Un errore `validation` porta `error.diagnostics` (ADR-0002); in uscita umana le
diagnostiche che hanno un file vanno su stderr prima della riga `error:` (quella di un'espressione
della riga di comando è già nel messaggio). Il nuovo tipo `test_failed` (codice 2) è
quello dei controlli falliti (`diff --check`, poi `scenario` e `golden`); un comando che fallisce
così può aggiungere `data` con il proprio risultato.

## Alternative considerate

- `--from` senza scena (solo il gioco): non saprebbe quali sistemi far girare per una scena
  `builtin:` (ADR-0097).
- `--ticks` assoluto con `--from` (fino al tick N): due significati per la stessa opzione; contare i
  tick da eseguire è uguale con e senza `--from`.
- Uno snapshot finale solo su richiesta (`--snapshot FILE`): un'opzione in più per avere sempre lo
  stesso artefatto; il design (§9) e ADR-0002 elencano già lo snapshot fra gli artefatti di
  un'esecuzione, e costa un solo snapshot a fine run.
- `--set` senza entità solo per le risorse: esperimenti come "tutti i bot reagiscono in 150 ms"
  richiederebbero un `--set` per bot.
- `diff` con codice 2 quando differisce, sempre: lo strumento di ispezione fallirebbe nell'uso
  normale; `--check` lo rende un controllo solo quando lo si chiede.
- Le entità degli scenari controllate solo come warning: un nome sbagliato in un'aspettativa
  passerebbe la validazione e fallirebbe solo eseguendo; le entità create durante la partita (il
  giocatore, in M9) richiederanno un elenco dichiarato dal gioco.
- Diagnostiche di `validate` sempre su stdout: un fallimento metterebbe il risultato su stdout,
  contro ADR-0002.

## Conseguenze

- `ferro_cli` dipende da `angle_trainer` (percorso), `ferro_scene`, `ferro_ecs`, `ferro_input`,
  `ferro_audio`, `ferro_ui` e `ferro_testkit`, e inoltra `window` e `audio-device` (ADR-0001).
- I file di `ferro sim` diventano cinque (ADR-0014 riceve la riga "Precisata da: ADR-0099").
- Il test della DoD in `crates/ferro_cli/tests/` fa `inspect --tick N`, poi `sim --from` e confronta
  `snapshot.json`, `hashes.jsonl` ed `events.jsonl` con l'esecuzione diretta, byte per byte.
- Quando il gioco creerà entità durante la partita (giocatore, M9), il controllo delle entità degli
  scenari dovrà accettare anche i nomi che il gioco dichiara.
