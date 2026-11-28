# ADR-0003: Toolchain bloccata e linker

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M0

## Contesto

Il design (§10) chiede Rust stable, edition 2024, e un linker veloce (mold su Linux). Il
determinismo vale "per stessa build" (§1): toolchain diverse tra macchine o tra CI e locale
producono binari diversi, lint diversi e, per il renderer, immagini potenzialmente diverse.

## Decisione

- `rust-toolchain.toml` blocca la toolchain a **1.100.1** (ultima stable al 2026-11-28) con
  `rustfmt` e `clippy`; `rust-version = "1.100"` nel workspace. rustup la installa da solo al
  primo comando `cargo`. Si aggiorna solo deliberatamente, in un commit dedicato che fa
  passare di nuovo tutti i controlli.
- **Linker**: nessuna configurazione di mold nel repository. Su `x86_64-unknown-linux-gnu`
  la toolchain stable usa già `rust-lld` come linker predefinito, che dà gran parte del
  guadagno di mold senza dipendenze di sistema; un `.cargo/config.toml` che imponesse mold
  romperebbe la build su ogni macchina (o agente nel cloud) senza mold installato. Chi lo
  vuole lo configura nel proprio `~/.cargo/config.toml`. Su Windows si usa il linker MSVC
  predefinito.
- Il profilo dev resta quello del design (`opt-level = 1` per il codice, `3` per le
  dipendenze) con `debug = false` per le sole dipendenze, che riduce tempi di link e spazio.

## Alternative considerate

- `channel = "stable"` senza versione: CI e locale divergerebbero a ogni rilascio di Rust.
- mold imposto nel repository: guadagno marginale rispetto a `rust-lld`, build rotta dove non
  è installato.

## Conseguenze

- La CI installa la toolchain dal file prima di compilare.
- Il report di ogni milestone indica la toolchain usata.
