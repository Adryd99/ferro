# ADR-0008: Golden image canoniche su lavapipe con Mesa bloccata

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M0 (vale da M3)

## Contesto

Il design (§9) rende le golden con lavapipe a risoluzione fissa. Un aggiornamento di Mesa
nell'immagine del runner cambia i pixel e fa fallire i golden senza che il codice sia cambiato.
GPU diverse (la GPU dell'utente, WARP su Windows) producono pixel diversi.

## Decisione

- Le golden sono **canoniche su Linux + lavapipe** con una versione di Mesa **bloccata**:
  il job golden della CI gira in un container `ubuntu:24.04` identificato per digest e installa
  i pacchetti da uno snapshot dell'archivio Ubuntu (`APT::Snapshot`), con
  `mesa-vulkan-drivers=25.2.8-0ubuntu0.24.04.5` (LLVM 20.1.2). La stessa versione di Mesa si
  usa in locale in WSL (Ubuntu 24.04) per generare e aggiornare le golden.
- llvmpipe genera codice diverso secondo la CPU (AVX2 o AVX-512): in CI **e in locale**
  si impostano `GALLIUM_OVERRIDE_CPU_CAPS=avx` e `LP_NATIVE_VECTOR_WIDTH=256`, e il driver si
  forza con `VK_DRIVER_FILES=/usr/share/vulkan/icd.d/lvp_icd.json`, `WGPU_BACKEND=vulkan`,
  `WGPU_ADAPTER_NAME=llvmpipe` (letti dagli helper env di wgpu).
- Convenzione dei test: i test golden sono `#[ignore]` e hanno `golden` nel nome; il job li
  esegue con `cargo test ... -- --ignored golden`. Render e differenze vanno in
  `target/golden-output/`; `FERRO_GOLDEN_BLESS=1` riscrive le immagini di riferimento.
- Risoluzione 960×540, seed e camere fissi, nessun effetto temporale; confronto con soglia per
  pixel e percentuale massima di pixel diversi, con immagine di differenza in output.
- Su Windows e su GPU reali i test golden vengono **saltati** (riportati come `skipped`, non
  come successo); gli screenshot su GPU reale servono per il controllo a vista e le
  prestazioni.
- `ferro golden --update` si esegue solo nell'ambiente canonico e solo dopo aver aperto le
  nuove immagini (design §9).

## Alternative considerate

- Golden per ogni piattaforma: moltiplica le immagini da mantenere.
- Tolleranze larghe per assorbire driver diversi: nasconderebbero regressioni reali.

## Conseguenze

- `ferro_testkit` identifica l'adapter (nome e driver) e salta i golden se non è lavapipe
  con la versione attesa, salvo override esplicito.
