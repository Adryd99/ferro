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
  il job golden della CI gira in un container identificato per digest; la stessa versione di
  Mesa si usa in locale in WSL (Ubuntu 24.04) per generare e aggiornare le golden.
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
