# ADR-0006: Sviluppo in parallelo, ordine delle milestone, autonomia

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M0
- Precisata da: [ADR-0235](0235-repository-pubblico-e-ci.md) (repository pubblico su GitHub, pubblicazione di `main` con l'email nascosta, CI)

## Contesto

Il design (§11, §12) prevede milestone in sequenza e, a fine milestone, di fermarsi e
aspettare conferma. Il 2026-11-28 l'utente ha chiesto di implementare l'intero design da M0 a
M10 senza fermarsi, usando più agenti in parallelo, e di prendere autonomamente la scelta più
opportuna in caso di dubbio.

## Decisione

- **Autonomia**: a fine milestone si scrive il report in `docs/milestones/Mx.md` e si
  prosegue senza attendere conferma. Nei casi dubbi l'agente sceglie l'opzione più semplice
  coerente con il design e la scrive come ADR.
- **DoD che richiedono l'utente** (M4: look validato dall'utente sugli screenshot; M9: l'utente
  gioca a 240+ fps e chiude i feedback di feel): l'agente verifica tutto ciò che può (screenshot
  aperti e controllati, benchmark sulla GPU locale) e segna la voce "in attesa dell'utente" nel
  report, senza bloccare le milestone successive.
- **Ordine**: le fondamenta sono sequenziali (M0 → M1 → M2: ECS, loop, scene, reflection).
  Poi le crate indipendenti avanzano in parallelo su branch e worktree git separati:
  render (M3 → M4 → parte render di M8), fisica (M5), input e controller FPS (M6), pipeline
  asset (M7), audio e UI (M8), test kit. Il trainer (M9) e la rifinitura (M10) chiudono.
  Questo anticipa fisica e input rispetto al look completo, come suggerito in revisione.
- **Integrazione**: un branch entra in `main` solo se sono verdi `cargo fmt --check`,
  `cargo lint`, `cargo lint-headless`, `cargo test --workspace` e
  `cargo test --workspace --no-default-features`. "Verde in CI" diventa "verde in locale su
  Windows e su Linux (WSL)" finché non esiste un repository remoto (decisione aperta).
- **Git**: commit locali su `main` a ogni integrazione; nessun push senza un remoto scelto
  dall'utente.

## Alternative considerate

- Milestone strettamente sequenziali: più lente e senza vantaggi una volta stabili le API di
  base.

## Conseguenze

- Le API di `ferro_core`, `ferro_ecs` e `ferro_app` vanno stabilizzate prima delle onde
  parallele; i cambi successivi passano da un ADR.
