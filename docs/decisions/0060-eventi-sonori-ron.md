# ADR-0060: Eventi sonori in RON — formato, unità di volume e validazione

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M8
- Precisata da: [ADR-0132](0132-strumenti-dei-contenuti-condivisi.md) (file audio con la `ContentRoot` di `ferro_core`, posizioni con `RonSlice`, cartella `sounds/` elencata con `ContentRoot::list`)

## Contesto

Il design (§8) vuole bus master, sfx, musica e voce, suoni 3D con attenuazione e panning ed
"eventi sonori dichiarati in RON (`sounds/*.ron`): variazioni casuali seminate di pitch e
volume". Non dice come è fatto un file, come si chiama un evento dal codice o dai prefab, in che
unità si scrivono i volumi (lineari o dB) né quali valori sono validi.

## Decisione

- **Un file per evento**: `sounds/**/*.ron` contiene un `SoundDef(...)`. L'id dell'evento è il
  percorso del file relativo a `content/` (`sounds/rifle_shot.ron`), come per prefab e materiali
  (design §5): i prefab lo citano così e il gameplay lo passa a `AudioEngine::play`.
  `SoundLibrary::load_dir` legge i file in ordine di percorso e riporta tutti i problemi insieme.
- **Campi** (`deny_unknown_fields`, default tra parentesi):
  - `files`: uno o più file audio (`.wav`, `.ogg`, `.flac`, `.mp3`, percorsi relativi a
    `content/`, senza `#etichetta`); ogni file è una variazione, ripetere un file ne aumenta la
    probabilità;
  - `volume: (min, max)` (`(1.0, 1.0)`) e `pitch: (min, max)` (`(1.0, 1.0)`): intervalli da cui
    si estrae un valore a ogni play (ADR-0061);
  - `bus`: `Sfx` (default), `Music` o `Voice`;
  - `spatial`: assente per i suoni 2D; per i suoni 3D
    `(min_distance: 1.0, max_distance: 50.0, rolloff: Inverse)` (oppure `Linear`, ADR-0062);
  - `looping` (`false`): la voce suona finché non la si ferma (musica, ambienti).
- **Unità**: ogni volume (eventi, parametri di play, bus, log) è un **guadagno lineare
  d'ampiezza**: `1.0` invariato, `0.5` ≈ −6 dB, `0.0` silenzio. I decibel esistono solo al
  confine con kira: `20·log10(v)`, e `v ≤ 0.001` diventa silenzio (−60 dB, la soglia di kira).
  Il pitch è un **fattore di velocità di riproduzione** (`1.0` originale, `2.0` un'ottava sopra),
  non semitoni.
- **Validazione** (errori come `Diagnostic` con file, riga cercata nel testo, campo — `files[1]`,
  `spatial.max_distance` —, atteso e trovato): `0 ≤ min ≤ max ≤ 4` per il volume (+12 dB),
  `0.25 ≤ min ≤ max ≤ 4` per il pitch, `0 < min_distance < max_distance`, almeno un file,
  estensione supportata, bus diverso da `Master`. I limiti stretti scoprono le confusioni di unità
  (dB o percentuali al posto di guadagni, semitoni al posto di fattori).
- **Caricamento** (`AudioEngine::load`): ogni file citato si decodifica una volta con kira
  (symphonia, Rust puro, nessuna libreria di sistema, anche in headless). File mancanti,
  illeggibili o vuoti sono errori di validazione riferiti al `.ron` che li cita e al campo, non
  crash; il caricamento è tutto o niente. Le definizioni lette da `load_dir` conservano il testo
  del file, così anche questi errori hanno la riga e la colonna della stringa in `files`.
- **Maiuscole**: ogni segmento del percorso deve coincidere con il nome su disco, maiuscole
  comprese, su ogni sistema. Un file che Windows o macOS troverebbero solo ignorando le maiuscole
  è un errore che riporta il nome su disco: su Linux (la CI) non si troverebbe.

## Alternative considerate

- Volumi in dB: più vicini al sound design, ma i moltiplicatori del gameplay, il cursore delle
  impostazioni e l'attenuazione sono lineari; due unità nello stesso motore confondono.
- Più eventi in un file (`sounds/weapons.ron#shot`): meno file, ma riferimenti diversi da prefab e
  materiali.
- Suoni sul bus master: aggirerebbero i cursori sfx, musica e voce del menu.
- Percorsi senza distinzione di maiuscole anche su Linux: un indice dei nomi per cartella in più,
  e due file che differiscono solo per le maiuscole diventerebbero ambigui.

## Conseguenze

- `ferro validate` usa `SoundLibrary::load_dir` e `AudioEngine::load` con il backend nullo;
  `ferro schema` espone lo schema di `SoundDef` (derivato con `JsonSchema`).
- I file audio sono asset binari in Git LFS; i test generano i WAV al volo.
