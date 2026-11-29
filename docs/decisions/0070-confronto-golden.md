# ADR-0070: Confronto delle golden, ambiente canonico e file di output

- Stato: Accettata
- Data: 2026-11-28
- Milestone: test kit (onda 1; vale da M3)
- Precisata da: [ADR-0201](0201-comando-ferro-golden.md) (`ferro golden`, manifest e riferimenti orfani)

## Contesto

Il design (§9) chiede un confronto "con tolleranza percettiva (differenza per pixel con soglia e
percentuale massima di pixel diversi)" e un'immagine di differenza; ADR-0008 fissa l'ambiente
canonico (lavapipe con Mesa bloccata), la convenzione dei test (`#[ignore]`, `golden` nel nome),
la cartella `target/golden-output/` e `FERRO_GOLDEN_BLESS=1`, e chiede che fuori dall'ambiente
canonico i golden risultino `skipped`. Restano da decidere la metrica, le soglie di default, i
nomi dei file, il comportamento del bless, i controlli esatti sull'adapter e come si vede uno
`skipped` dentro `cargo test`, che non ha uno stato "saltato" a runtime.

## Decisione

- **Metrica**: ΔE CIE76 (distanza euclidea in CIELAB, bianco D65) per pixel, dopo la
  conversione sRGB 8 bit → lineare → XYZ → Lab. L'alpha si gestisce componendo ogni pixel su
  nero e su bianco (in luce lineare) e prendendo il ΔE maggiore: pixel trasparenti di colore
  diverso risultano uguali, ogni cambiamento visibile di alpha conta.
- **Soglie** (`ImageTolerance`): un pixel è *diverso* se ΔE > `max_delta_e`; il confronto
  passa se `pixel diversi / pixel totali ≤ max_differing_ratio` (frazione 0..=1). Default
  `max_delta_e = 2.3` (soglia di percettibilità di CIE76) e `max_differing_ratio = 0.0001`
  (0,01 %, 51 pixel a 960×540); ogni test può cambiarle. Dimensioni diverse = fallimento.
- **Immagine di differenza**: copia in grigi del riferimento attenuata al 40 %, pixel sopra
  soglia in rosso pieno, pixel cambiati ma entro soglia in ambra. Il risultato
  serializzabile riporta dimensioni, pixel cambiati e diversi, rapporto, ΔE massimo, riquadro
  dei pixel diversi, tolleranza ed esito.
- **File**: riferimento in `content/golden/<scena>/<camera>_<tick>.png`, con `<scena>` = nome
  del file della scena senza estensione e nomi fatti solo di `[A-Za-z0-9_-]`. In
  `target/golden-output/<scena>/`, a ogni confronto eseguito: `<camera>_<tick>.png` (render) e
  `<camera>_<tick>.json` (report); se i pixel differiscono anche `.diff.png`, `.expected.png`
  e `.compare.png` (riferimento, render e differenza affiancati con etichette, da aprire in una
  sola lettura). Questi tre file di un'esecuzione precedente vengono cancellati all'inizio del
  confronto, così non si guarda mai una differenza vecchia. Un golden saltato non scrive nulla
  e cancella tutti i suoi file rimasti da un'esecuzione precedente (render, differenze e
  report), così la cartella mostra solo l'ultima esecuzione. Un PNG direttamente in `golden/`
  o con un nome diverso da `<camera>_<tick>.png` è un errore. Un riferimento che è un
  puntatore Git LFS (clone senza `git lfs`) è un errore che chiede `git lfs pull`.
  La cartella `target` è l'antenato dell'eseguibile (test o CLI) che contiene `CACHEDIR.TAG`,
  quindi rispetta `CARGO_TARGET_DIR`; altrimenti `CARGO_TARGET_DIR`, altrimenti `./target`.
- **Bless** (`FERRO_GOLDEN_BLESS=1`): scrive il riferimento solo se manca o se i pixel
  cambiano (nessun file LFS riscritto a vuoto, e mai sopra un puntatore LFS), e solo
  nell'ambiente canonico: con `force` o su un adapter diverso il bless fallisce con l'elenco
  delle differenze di ambiente, anche quando il gate salterebbe i golden (un bless rifiutato
  non è mai uno `skipped`).
- **Gate dell'ambiente**: funzione pura su nome, driver, info del driver e backend
  dell'adapter wgpu, più il valore di `GALLIUM_OVERRIDE_CPU_CAPS` e il flag `force`. Canonico:
  backend `vulkan`, driver `llvmpipe`, `Mesa 25.2.8-0ubuntu0.24.04.5`, `LLVM 20.1.2`,
  `256 bits` nel nome (verifica `LP_NATIVE_VECTOR_WIDTH=256`), `GALLIUM_OVERRIDE_CPU_CAPS=avx`.
  Se qualcosa non torna i golden sono saltati, salvo `FERRO_GOLDEN_FORCE=1`: si eseguono e il
  report elenca le differenze di ambiente.
- **Skipped**: è uno stato a sé nei report e nei riepiloghi, mai contato come superato. In
  `cargo test` l'helper di asserzione scrive `golden SKIPPED ...` direttamente sullo stderr del
  processo (non catturato da libtest) e ritorna. Con `FERRO_GOLDEN_REQUIRE=1` uno skip diventa
  un fallimento: va impostato nel job golden della CI, perché un ambiente sbagliato faccia
  fallire il job invece di farlo passare senza aver confrontato nulla.
- Le variabili `FERRO_GOLDEN_*` accettano `1`/`true`, `0`/`false` o il valore vuoto; ogni
  altro valore è un errore (nessuna configurazione ignorata in silenzio).

## Alternative considerate

- Metrica YIQ di pixelmatch: diffusa ma con unità meno interpretabili; CIEDE2000: più
  complessa senza vantaggi pratici a soglie così basse; differenza massima per canale: non
  percettiva.
- Soglia separata sul canale alpha: meno rigorosa della composizione su nero e bianco.
- Skip come fallimento sempre: renderebbe rossi i test golden su Windows, dove ADR-0008 li
  vuole saltati.

## Conseguenze

- `ferro_testkit::golden` espone percorsi, confronto, gate e report; i test golden dei giochi e
  `ferro golden` usano lo stesso codice.
- Un aggiornamento di Mesa cambia insieme `GoldenEnvironment::canonical()`, il digest e
  `MESA_VERSION` della CI (ADR-0008).
- Il job golden della CI deve impostare `FERRO_GOLDEN_REQUIRE=1`.
