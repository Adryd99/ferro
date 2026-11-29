# ADR-0031: Manifest `.meta.ron`, hash dei contenuti e licenze

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M7 (fase 1: runtime)
- Precisata da: [ADR-0131](0131-comandi-della-cli-per-gli-asset.md) (`ferro validate` sui manifest, budget compresi; uscita di `ferro assets licenses`)

## Contesto

Il design vuole un `*.meta.ron` accanto a ogni asset importato con sorgente, hash, impostazioni
di import e licenza (§5), una pipeline ripetibile verificata dagli hash (§7) e il comando
`ferro assets licenses` per i crediti (§7, §9). Non fissa il nome del file, l'algoritmo e la
forma degli hash, i campi della licenza né cosa controlla la validazione.

## Decisione

- **Un manifest per import**, accanto all'output principale e con il suo nome più
  `.meta.ron`: `processed/props/crate.glb` → `processed/props/crate.glb.meta.ron`. Il nome
  completo evita collisioni tra output con lo stesso nome ed estensioni diverse.
- **Campi** (struct `AssetMeta`, `deny_unknown_fields`, JSON Schema generato):
  - `source`: `AssetPath` del file grezzo, dentro `content/` (di solito `raw/...`). Un sorgente
    che arriva da fuori viene prima copiato in `raw/` (design §7: gli asset entrano in
    `content/raw/`).
  - `source_hash`: hash dei byte del sorgente.
  - `settings`: impostazioni dell'import. Fase 1: `profile` (`hero_weapon`, `character`,
    `prop`, `prop_large`, `architecture`, gli stessi nomi di `--profile`), `height` in metri,
    `stylize`. I campi aggiunti dopo hanno un default, così i manifest esistenti restano
    validi.
  - `license`: `name` (identificatore SPDX come `CC0-1.0` o `CC-BY-4.0`, oppure il nome della
    licenza), `author`, `source` (provenienza: `Tripo`, `ambientCG`, `Poly Haven`, ...), `url`
    opzionale.
  - `outputs`: elenco di `(path, hash)` nell'ordine in cui la pipeline li scrive.
- **Hash**: xxh3 a 64 bit dei byte del file, scritto come `"xxh3:<16 cifre esadecimali
  minuscole>"`. Il prefisso rende esplicito l'algoritmo se un giorno cambia.
- **Formato del testo**: RON di `ferro_core::to_ron` con fine riga LF anche su Windows (ron
  usa CRLF su Windows per default), campi opzionali assenti omessi: stesso import, stessi byte
  del manifest su ogni piattaforma.
- **Validazione** in due livelli, con `Diagnostic` (file, campo, atteso, trovato):
  - `validate`: struttura (licenza con nome, autore e provenienza non vuoti; `height` finita e
    positiva; almeno un output; output senza duplicati e diversi dal sorgente). La parte che
    una richiesta d'import decide da sola (sorgente, impostazioni, licenza, input) è anche una
    funzione a sé, `validate_request`, con diagnostiche senza file: l'import la esegue prima
    di qualsiasi lavoro (ADR-0032);
  - `verify`: confronto con i file su disco. Sorgente cambiato o mancante → warning ("rilancia
    `ferro import`"); output mancante o con hash diverso → errore.
- **Licenze**: `collect_licenses` legge tutti i `*.meta.ron` sotto `content/` in ordine di
  percorso e restituisce le voci e i problemi trovati, senza fermarsi al primo manifest rotto.

## Alternative considerate

- Un manifest per ogni output: licenza e impostazioni duplicate in ogni file.
- SHA-256: più lento e più lungo da leggere; per riconoscere un file cambiato basta xxh3.
- Hash come intero in RON: illeggibile e senza algoritmo dichiarato.
- Manifest chiamato come il sorgente (`crate.meta.ron`): collide tra `crate.glb` e `crate.png`.

## Conseguenze

- `ferro import` (fase 2) scrive il manifest dopo gli output e `ferro validate` può chiamare
  `verify` per segnalare asset processati non più allineati al sorgente.
- `ferro assets licenses` è una stampa di `collect_licenses` (testo o JSON).
- Richiesta a `ferro_core`: `to_ron` dovrebbe fissare `new_line("\n")`; finché non lo fa,
  `ferro_assets` normalizza i fine riga.
