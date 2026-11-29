# ADR-0131: Comandi della CLI per gli asset — `ferro import`, `ferro assets licenses`, validazione

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M7
- Precisata da: [ADR-0133](0133-anteprima-dell-import.md) (anteprima di ogni modello con `ferro_render`, `--no-preview`, un avviso quando non si può disegnare)

## Contesto

La pipeline di import è una libreria (`ferro_assets::pipeline`, ADR-0032, ADR-0033, ADR-0034) e i
manifest hanno hash e licenze (ADR-0031). Il design (§7, §9) chiede `ferro import <file> --profile
<p>`, `ferro assets licenses` e un `ferro validate` che controlli anche "i budget degli asset".
ADR-0002 fissa envelope e codici di uscita, ADR-0099 i formati di `validate` e `schema`. Restano da
fissare: come la riga di comando diventa una richiesta d'import (tipo, sorgente fuori da
`content/`, opzioni che valgono solo per alcuni tipi, licenza alla seconda importazione), cosa
stampano i comandi, come si classificano gli errori e cosa controlla `validate` su manifest, file di
collisione, configurazione e budget.

## Decisione

**`ferro import <file> [opzioni]`** chiama `import_model`, `import_material` o `import_hdri` con
le opzioni della pipeline e nient'altro:

| Opzione | Campo della pipeline | Vale per |
|---------|----------------------|----------|
| `--profile <p>` (`hero_weapon`, `character`, `prop`, `prop_large`, `architecture`) | `ImportSettings.profile` | modelli, obbligatoria |
| `--height <m>` | `ImportSettings.height` | modelli |
| `--stylize` | `ImportSettings.stylize` | modelli e materiali |
| `--no-blender` | `MeshTools::Builtin` | modelli |
| `--no-preview` | `ImportOptions.preview` = `None` (ADR-0133) | modelli |
| `--output <percorso>` | `output` (per i materiali il prefisso) | tutti; default: lo specchio in `processed/` (`default_output`, `default_prefix`) |
| `--license`, `--author`, `--source`, `--url` | `License` (`name`, `author`, `source` = provenienza, `url`) | tutti |
| `--threads <n>` | `ImportOptions.threads` (non cambia i byte) | tutti; default: i core disponibili, al più 16 |
| `--out <cartella>` | `ImportOptions.work` = `<out>/import/<nome>` | tutti; default `out` |

- **Tipo** dall'estensione (`ImportKind::of`): `glb`/`gltf` modello, `png`/`jpg`/`jpeg` albedo di
  un materiale tileable, `hdr`/`exr` HDRI; altro è un errore `usage`. Un'opzione che non vale per il
  tipo è un errore `usage` (come `--seed` con `--from`): nessuna opzione si ignora in silenzio.
- **Sorgente**: un percorso di contenuto (`raw/props/crate.glb`) o un percorso del file system. Un
  file fuori dalla cartella dei contenuti si copia prima in `raw/` con `stage_source` (ADR-0032):
  modelli in `raw/<weapons|characters|props|architecture>/` secondo il profilo, materiali in
  `raw/materials/` insieme alle altre mappe del set trovate accanto all'albedo
  (`MaterialMaps::discover` sulla cartella d'origine, la cartella corrente per un nome senza
  cartella come `rock_Color.png`), HDRI in `raw/hdri/`. Un file dentro `content/` ma fuori da
  `raw/` non si copia: la pipeline chiede di spostarlo. La copia avviene dopo i controlli di riga
  di comando, configurazione, licenza e Blender, subito prima dell'import. Fra questi ci sono
  anche quelli della richiesta che la pipeline ripeterebbe dopo la copia: la forma di `--output`
  (un `.glb` intero sotto `processed/` per un modello, un `.ktx2` per un HDRI, un prefisso sotto
  `processed/` per un materiale) e i valori di licenza e impostazioni (`validate_request`: campi
  vuoti, un URL che non è un indirizzo web), errori `usage` che nominano l'opzione. Se l'import
  poi fallisce (per esempio una mesh piatta per una collisione convessa) il sorgente resta in
  `raw/`, perché un sorgente grezzo non si cancella mai, e il comando successivo lo riusa (stessi
  byte) o lo importa direttamente da `raw/`.
- **Licenza**: ogni opzione sostituisce il suo campo; i campi non dati vengono dal manifest
  esistente dello stesso output **se** ha lo stesso sorgente, così reimportare (budget o
  configurazione cambiati) non richiede di riscrivere la licenza. Per un asset nuovo `--license`,
  `--author` e `--source` sono obbligatori (errore `usage` con le opzioni mancanti). Un manifest
  che esiste ma non si legge non è una licenza mai registrata: se manca un'opzione il comando
  fallisce con `validation` e la diagnostica del manifest ("fix the manifest, or give ..."); con
  le tre opzioni l'import procede e lo riscrive.
- **Configurazione**: `import.ron` alla radice dei contenuti se esiste (`ImportConfig::load`,
  registrato come input del manifest), altrimenti i default del design.
- **Blender** si cerca solo per i modelli senza `--no-blender` (`Blender::locate`: `FERRO_BLENDER`,
  `PATH`, installazione di default); materiali e HDRI non lo usano.
- **Anteprima** (ADR-0133): ogni modello riceve il suo contact sheet in `processed/previews/`,
  disegnato offscreen da `ferro_render`; `--no-preview` lo salta, e un'anteprima che non si può
  disegnare (per esempio senza un adapter GPU) è un avviso del report, non un errore.
- **Uscita umana**: il report dell'import a sezioni (sorgente e output, strumenti, pulizia, LOD con
  triangoli e vertici, texture con ruolo, lato, formato, mip e densità, collisione, controlli del
  budget, output con hash, file rimossi, file copiati in `raw/`, avvisi). **`--json`**: `data` ha i
  campi di `ImportReport` più `kind` (`model`, `material`, `hdri`), `staged` (i file copiati in
  `raw/`), `work` e `within_budget`.
- **Errori** (`ImportError::is_user_error` → 1, altrimenti 3): impostazioni, sorgente, glTF, KTX2 e
  contenuti illeggibili → `validation` con le diagnostiche; scrittura nella cartella di lavoro o nei
  contenuti → `io`; Blender mancante, non valido o fallito → **`tool`** (nuovo tipo, codice 1: uno
  strumento esterno necessario manca o fallisce; il messaggio dice come installarlo, impostare
  `FERRO_BLENDER` o usare `--no-blender`); errore interno → `internal` (3). Un import completato ma
  **fuori budget** ha scritto i file: il report si stampa (in JSON è il `data` del fallimento) e il
  comando fallisce con `validation`, una diagnostica per controllo fallito, come farebbe
  `ferro validate` subito dopo.

**`ferro assets licenses`** stampa `collect_licenses`: una tabella (asset sorgente, licenza, autore,
provenienza, URL) in ordine di manifest e poi i crediti raggruppati per licenza. `--json`: `data` con
`content`, `count`, `entries`, `credits` (`[{license, entries}]`, licenze in ordine) e
`diagnostics`. Un manifest illeggibile o non valido rende l'elenco incompleto: dopo l'elenco il
comando fallisce con `validation` (codice 1) e le diagnostiche (in JSON l'elenco resta nel `data`
del fallimento); i soli warning non fanno fallire.

**`ferro validate`** riconosce tre formati in più (prima di quelli di ADR-0099, per suffisso):

| File | Formato | Controllo |
|------|---------|-----------|
| `*.meta.ron` | `asset_meta` | parsing con posizioni, `AssetMeta::validate`, `verify` (output mancanti o con hash diverso: errore; sorgente o input cambiati: warning) e budget |
| `*.collision.ron` | `collision` | `CollisionShapes::from_ron` di `ferro_physics` (ADR-0130): parsing con posizioni e controlli di ogni forma |
| `import.ron` alla radice | `import_config` | `ImportConfig::from_ron` |

- **Budget** (ADR-0032, ADR-0033) con la configurazione della cartella (`import.ron` o i default;
  se `import.ron` ha errori i budget non si controllano: lo dicono i suoi errori e un warning su
  ogni manifest controllato, che vale anche quando `import.ron` non è fra i file scelti): per un manifest
  con profilo, LOD0 (mesh 0 del GLB fra gli output) oltre il massimo di triangoli è un **errore**,
  sotto il minimo un warning, e i LOD che non semplificano danno gli stessi warning dell'import; ogni
  texture oltre `texture_size` del profilo è un errore; le texture di un materiale tileable (senza
  profilo) oltre `material_texture_size` sono un errore; gli HDRI non hanno budget. Gli errori
  stanno nel manifest, alla riga dell'output, e il messaggio nomina l'asset, i numeri e cosa fare
  (rilanciare `ferro import` o cambiare il budget in `import.ron`).
- Le diagnostiche senza riga (di `validate` e `verify`) si posizionano sul loro campo con
  `SourceMap` (ADR-0093).
- `ferro schema` elenca e stampa i tre formati nuovi.

## Alternative considerate

- **Un'opzione `--license` sola con un formato composto** (`"CC0-1.0;Autore;Tripo"`): da
  interpretare e da citare negli errori; quattro opzioni corrispondono ai campi del manifest.
- **Licenza sempre obbligatoria**: ogni reimportazione la riscriverebbe, con il rischio di
  cambiarla per sbaglio.
- **Opzioni non pertinenti ignorate** (`--profile` su un HDRI): un errore di battitura passerebbe
  inosservato.
- **Budget superato come warning**: il design chiede un modello "entro budget" (DoD di M7);
  l'import non lo garantisce sempre (decimazione che si ferma, configurazione cambiata dopo).
- **`assets licenses` che non fallisce mai**: un credito mancante per un manifest rotto passerebbe
  inosservato.
- **Tipo di errore `not_found` per Blender**: non copre lo script che fallisce, e un tipo per
  strumento sarebbe troppo fine; `tool` copre entrambi.

## Conseguenze

- `ferro_cli` dipende da `ferro_assets` e `ferro_physics`.
- `crates/ferro_cli/src/output.rs` aggiunge `Failure::tool`; ADR-0002 resta valido (i tipi
  `usage`, `not_found`, `io`, `validation`, `test_failed`, `internal` più `tool`).
- ADR-0002, ADR-0031, ADR-0032 e ADR-0099 ricevono la riga "Precisata da: ADR-0131".
- Test end-to-end in `crates/ferro_cli/tests/`: import di un modello procedurale con
  `--no-blender` (testo, JSON, codici, licenza riusata, copia in `raw/`, sorgente che resta in
  `raw/` dopo un import fallito, fuori budget, `--output`, `--height` e `--stylize`, un `.gltf`
  con il buffer esterno, un manifest illeggibile, output e licenze rifiutati prima della copia),
  lo stesso con Blender se è installato (altrimenti `skipped`), materiali (anche per nome dalla
  cartella del set, con `--output` come prefisso) e HDRI, `assets licenses`, e `validate` con
  manifest, collisioni e budget, compresi i casi rotti.
