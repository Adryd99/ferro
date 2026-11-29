# ADR-0161: `ferro new <gioco>` — crate del gioco e registrazione nella CLI

- Stato: Accettata
- Data: 2026-11-28
- Milestone: test kit e CLI (onda 3)

## Contesto

Il design (§9) vuole `ferro new <gioco>`: "crea una crate gioco con cartelle `content/`, scena
vuota, `CLAUDE.md`"; il §10 fissa le cartelle di `content/`, ADR-0097 la forma di un gioco
(`Game` con nome, descrizione, cartella dei contenuti e `setup`) e ADR-0005 il fatto che la CLI
colleghi i giochi con una dipendenza di percorso (`crates/ferro_cli/Cargo.toml`) e l'elenco
`GAMES` (`crates/ferro_cli/src/games.rs`). Restano da fissare le regole del nome, come si trova
il workspace, quali file nascono e come si modificano i due file della CLI in modo prevedibile,
senza un parser di Rust e senza riformattare il resto.

## Decisione

**Nome**: `[a-z][a-z0-9_]*`, al massimo 64 caratteri. È un sottoinsieme delle regole di Cargo
scelto perché nome della crate, cartella, identificatore nel codice (`<nome>::GAME`) e `--game`
coincidano, senza trattini e senza maiuscole (file system che ignorano le maiuscole). Sono
rifiutati, con un errore `usage` che spiega la regola: le parole chiave di Rust (anche riservate,
`gen` compreso); i nomi che Cargo riserva (`alloc`, `core`, `std`, `proc_macro`, `test`,
`build`, `deps`, `examples`, `incremental`) e i nomi riservati di Windows (`con`, `prn`, `aux`,
`nul`, `com1`..`com9`, `lpt1`..`lpt9`); `ferro` e ogni `ferro_*` (le crate dell'engine); le chiavi
di `[workspace.dependencies]` e di `[dependencies]` di `ferro_cli` (`clap`, `glam`): il manifesto
della CLI avrebbe una chiave doppia o il gioco nasconderebbe una crate esterna.

**Workspace**: dalla cartella corrente verso l'alto, la prima cartella con un `Cargo.toml` che ha
la tabella `[workspace]` (come Cargo). È un workspace Ferro se contiene
`crates/ferro_cli/Cargo.toml` e `crates/ferro_cli/src/games.rs`, e se i suoi `members`
comprendono `games/*` (o `games/<nome>`); altrimenti `not_found` con quello che manca, senza
cercare più in alto. Una cartella `games/<nome>` (o un file) che esiste già è un errore `usage`.

**File creati** (UTF-8, fine riga `\n`), sotto `games/<nome>/`:

- `Cargo.toml`: come `games/angle_trainer` (versione, edizione, `rust-version`, `publish` e
  `[lints]` dal workspace), dipendenze `ferro_app` e `ferro_core` dalla tabella del workspace;
- `src/lib.rs`: la costante `GAME` (nome, descrizione, `content_dir =
  concat!(env!("CARGO_MANIFEST_DIR"), "/content")`, `setup` che non registra ancora nulla);
- `tests/smoke.rs`: il test di fumo, che costruisce l'app da `scenes/empty.ron` e la esegue per
  alcuni tick;
- `content/scenes/empty.ron`: una scena vuota che si carica (`Scene(seed: 1, entities: [])`);
- le altre cartelle del design §10 (`raw`, `processed`, `prefabs`, `materials`, `particles`,
  `sounds`, `style`, `input`, `scenarios`, `golden`), vuote, ognuna con un `.gitkeep`;
- `CLAUDE.md` in italiano: cosa è il gioco (da completare), la struttura di `content/`, i comandi
  per validare, simulare, ispezionare, eseguire gli scenari e giocare, il rimando al `CLAUDE.md`
  dell'engine.

**Registrazione nella CLI**: due blocchi delimitati da marcatori, una riga per gioco in ordine di
nome:

```toml
# ferro-new: games begin
angle_trainer = { path = "../../games/angle_trainer" }
# ferro-new: games end
```

```rust
pub const GAMES: &[Game] = &[
    // ferro-new: games begin
    angle_trainer::GAME,
    // ferro-new: games end
];
```

La modifica è testuale e deterministica: ogni marcatore deve comparire una volta sola, come riga
intera, e `begin` prima di `end`; la riga nuova (`<nome> = { path = "../../games/<nome>" }`,
`<nome>::GAME,` con l'indentazione del marcatore) va prima della prima riga del blocco con un
nome che segue in ordine, altrimenti prima di `end`; il resto del file non cambia e si mantiene
la sua fine riga (`\n` o `\r\n`). Un gioco già nel blocco, o marcatori mancanti, doppi o
invertiti, sono un errore `validation` con file, riga e cosa ci si aspettava. Dopo la modifica il
manifesto deve ancora essere TOML valido e avere la nuova dipendenza (controllo con
`toml_edit`).

**Ordine**: tutti i controlli e tutti i testi si preparano in memoria; poi si scrivono i file del
gioco (se la scrittura fallisce si cancella la cartella appena creata) e per ultimi i due file
della CLI, ognuno per intero. `--dry-run` fa gli stessi controlli, elenca file e modifiche e non
scrive nulla. Uscita umana: i file creati, le righe aggiunte e i passi successivi (ricompilare
`ferro`, che collega i giochi a tempo di compilazione e aggiunge la crate a `Cargo.lock`; con più
giochi `--game` diventa obbligatoria, ADR-0099); con `--json` `data` ha `name`, `workspace` (la
cartella), `dir` (`games/<nome>`), `files` (relativi al workspace, nell'ordine di creazione),
`edits` (`file`, `line` 1-based, `text` come scritto) e `dry_run`.

**Ordine dei controlli**: workspace, nome, `members`, cartella esistente, marcatori dei due file,
manifesto modificato; il primo che fallisce decide l'errore e nulla viene scritto.

## Alternative considerate

- Nomi con le regole complete di Cargo (trattini, maiuscole): nome della crate e identificatore
  nel codice divergerebbero, e due giochi potrebbero differire solo per le maiuscole.
- Modifica con un parser che riscrive i file (`toml_edit`, `syn`): riformatterebbe o
  richiederebbe dipendenze pesanti; i marcatori rendono la modifica prevedibile e verificabile.
- Elenco dei giochi generato da `build.rs` leggendo `games/`: magia nascosta e un gioco rotto in
  `games/` romperebbe la compilazione della CLI.
- Workspace dalla cartella dell'eseguibile (`CARGO_MANIFEST_DIR` di compilazione): `ferro new`
  scriverebbe nel checkout in cui è stato compilato, non in quello dell'utente.
- Test di fumo dentro `src/lib.rs`: la stessa sorgente non si potrebbe compilare dentro i test
  della CLI senza eseguire anche il test, che cerca la cartella dei contenuti del gioco.

## Conseguenze

- `crates/ferro_cli/Cargo.toml` e `src/games.rs` hanno i marcatori; `GAMES` diventa una slice.
- I test di `ferro new` lavorano su una copia temporanea dei file che il comando modifica e non
  creano mai giochi nel repository; il sorgente di `src/lib.rs` generato si compila anche dentro i
  test della CLI (un modulo che lo include), così un cambio di `Game` rompe subito il modello, e
  la scena vuota generata si carica e gira. Il crate generato intero (con `tests/smoke.rs`) lo
  compila il test ignorato `the_generated_crate_compiles_and_passes_clippy` di
  `crates/ferro_cli/tests/new.rs`: `ferro new demo_game` in un workspace temporaneo con i soli
  `games/*` come membri e le dipendenze dell'engine verso le crate del repository (percorsi
  assoluti, `Cargo.lock` copiato), poi `cargo clippy -p demo_game --all-targets --offline -- -D
  warnings` con una cartella target sua. Controlla tutto l'engine da capo (minuti), quindi gira
  su richiesta: `cargo test -p ferro_cli --test new -- --ignored generated_crate`, da ripetere
  quando cambiano il modello, `Game` o l'API delle esecuzioni (`RunOptions`, `run_headless`). Il
  flusso a mano (`cargo test -p <gioco>`, `ferro --game <gioco> validate|sim|scenario`, `ferro
  validate` senza `--game` che chiede di sceglierlo) è stato verificato il 2026-11-28.
- Con un secondo gioco collegato ogni comando che usa i contenuti chiede `--game` (ADR-0099).
  I test della CLI scelgono il trainer da sé: `common::ferro` (e l'aiuto di `tests/sim.rs`)
  aggiunge `--game angle_trainer` quando la riga di comando non sceglie un gioco, e i test di
  `games.rs` provano la scelta del gioco su elenchi dati, non su `GAMES`; così il primo `ferro
  new` lascia verdi i cinque controlli (verificato il 2026-11-29 con un secondo gioco provvisorio
  in `GAMES`: ogni test di `ferro_cli` passa).
- `toml_edit` ha la versione nel manifesto di `ferro_cli` (la tabella del workspace era fuori
  dall'ambito di questa onda): va spostata in `[workspace.dependencies]`.
