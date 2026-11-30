# ADR-0191: File dei light probe cotti (`.probes`)

- Stato: Accettata
- Data: 2026-11-29
- Milestone: M10
- Precisata da: [ADR-0192](0192-ferro-bake-e-probe-nelle-scene.md) (volume dei probe nell'ambiente
  della scena, file scritto da `ferro bake`, controlli di volume e di bake vecchio in
  `ferro validate`)

## Contesto

La scena del design (§5) referenzia la griglia cotta con
`environment: Environment(probes: "baked/range_a.probes")` e `ferro_scene::Environment` ha già
il campo `probes`. ADR-0102 rende `ProbeGrid` serializzabile e dice che lo scriverà `ferro bake`
(ADR-0190); `.gitattributes` mette già `*.probes` in Git LFS. Va scelto il formato:

- RON (`ProbeGrid` così com'è): coerente con il resto dei contenuti e leggibile, ma circa 11
  byte per numero (una griglia di 21 × 4 × 21 probe del trainer sono 48 000 numeri, mezzo MB) e
  una riscrittura completa nella storia di Git a ogni bake;
- un binario piccolo con un'intestazione testuale, in LFS: i binari sono ammessi come uscita di
  una pipeline (design §1), e il bake lo è.

Servono anche la convenzione del percorso e cosa controllerà `ferro validate`.

## Decisione

- **Formato binario con intestazione RON**, versione 1, interamente determinato dal contenuto
  (stessi dati, stessi byte su ogni piattaforma):
  1. la riga `FERRO-PROBES 1` seguita da LF: nome del formato e versione;
  2. l'intestazione `ProbeHeader(min, max, counts, payload_hash, bake)` scritta da
     `ferro_core::to_ron` (LF, quattro spazi), poi un LF e un byte NUL che la chiude;
  3. il payload: i coefficienti in f32 little-endian, 27 per probe (9 coefficienti × RGB)
     nell'ordine di `ProbeGrid::coefficients` (probe con x più veloce, poi y, poi z; base di
     ADR-0102), e nient'altro fino alla fine del file.
- `payload_hash` è l'XXH3-64 del payload (`Hash64`, 16 cifre esadecimali): un file troncato o
  rovinato è un errore, non una griglia sbagliata.
- `bake` (assente nelle griglie scritte a mano o di test) è un `BakeRecord`: `input_hash`
  (XXH3-64 di `BakeScene` e `BakeSettings` senza `threads`, con il prefisso `ferro.bake.v1`),
  `samples_per_probe`, `bounces`, `seed`, `invalid_probes` (quanti probe sono stati riempiti
  dai vicini). Niente date, tempi, nomi di macchina o numero di thread: rifare il bake di un
  ingresso invariato non cambia il file.
- **Dimensione**: 108 byte per probe più circa 400 byte di intestazione; il massimo di 65 536
  probe di ADR-0102 fa 7 MB.
- **Lettura** `ProbeFile::parse(bytes, file) -> Result<ProbeFile, Diagnostic>` (convenzione dei
  parser di contenuti) con file, riga e colonna dove ci sono, campo, atteso e trovato:
  - un puntatore LFS non scaricato (`version https://git-lfs.github.com/spec/v1`) dice di
    eseguire `git lfs pull`;
  - prima riga diversa, versione sconosciuta, intestazione senza NUL o non UTF-8;
  - errori RON dell'intestazione (sintassi, campi sconosciuti o mancanti) con la riga del file;
  - griglia non valida con le regole di `ProbeGrid::validate` (riga del campo nell'intestazione);
  - lunghezza del payload diversa da probe × 108 byte, hash diverso, coefficienti non finiti
    (indice del probe e del coefficiente e offset nel file).
- **Scrittura** `ProbeFile::to_bytes` valida la griglia prima di scrivere; `ProbeFile::write`
  crea la cartella; `ProbeFile::read` legge da disco.
- **Percorso**: `baked/<scena>.probes` nella cartella `content/` del gioco, dove `<scena>` è il
  percorso della scena dentro `scenes/` senza estensione (`scenes/range_a.ron` →
  `baked/range_a.probes`, `scenes/maps/b.ron` → `baked/maps/b.probes`); una scena fuori da
  `scenes/` tiene il suo percorso intero (`levels/a.ron` → `baked/levels/a.probes`). Lo calcola
  `bake::probe_path`. La scena lo referenzia in `environment.probes`: è un file di testo che
  l'agente modifica, `ferro bake` non lo riscrive (lo ricorda se il riferimento manca).
- **`ferro validate`** (fase della CLI), per ogni scena con `environment.probes`:
  - errore se il file non esiste (ContentRoot con maiuscole esatte e "did you mean", come gli
    altri riferimenti) o se `ProbeFile::parse` fallisce, con la sua diagnostica;
  - avviso se `bake.input_hash` è diverso da quello dell'ingresso attuale della scena (bake
    vecchio: "esegui `ferro bake <scena>`"), quando l'estrazione della scena è disponibile;
  - avviso per un `baked/*.probes` che nessuna scena referenzia.

## Alternative considerate

- RON: scartato per dimensione, tempo di lettura delle griglie grandi e storia di Git; resta il
  formato di `ProbeGrid` per i test e le scene scritte in codice.
- Coefficienti in f16: metà spazio, ma la griglia letta non sarebbe quella cotta e il confronto
  esatto dei test (hash, ripetibilità) diventerebbe un confronto con tolleranza.
- Intestazione binaria a lunghezza fissa: si legge senza parser, ma non si ispeziona con un
  editor di testo e ogni campo nuovo cambia il formato; quella RON è leggibile con `head` e
  tollera campi opzionali.
- Intestazione JSON: equivalente, ma i contenuti di Ferro sono RON e la diagnostica con riga e
  campo esiste già per RON.

## Conseguenze

- Il file sta in LFS (`.gitattributes` lo prevede già); i test lo scrivono in una cartella
  temporanea e fissano l'hash dei suoi byte invece di versionare un file binario.
- La fase di `ferro bake <scena>` usa `probe_path`, `ProbeFile::write` e `BakeRecord`; quella di
  `ferro validate` usa `ProbeFile::parse` e il confronto di `input_hash`.
- Un cambiamento del formato aumenta la versione della prima riga; i lettori rifiutano le
  versioni che non conoscono con un errore che lo dice.
