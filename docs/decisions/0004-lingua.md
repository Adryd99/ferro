# ADR-0004: Lingua di codice e documentazione

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M0

## Contesto

Il design è in italiano; l'ecosistema Rust, le librerie e i messaggi di clap sono in inglese.
Il codice lo scrive e lo legge un agente; i documenti li legge anche l'utente.

## Decisione

- **Inglese**: identificatori, commenti, doc comment, messaggi di log e di errore, testo della
  CLI (`--help`), nomi di file di codice e di test.
- **Italiano**: `docs/` (design, ADR, report delle milestone), `CLAUDE.md`, `README.md`.
- Testi mostrati al giocatore (menu, HUD del trainer): contenuti RON del gioco, in italiano.

## Alternative considerate

- Tutto in italiano: messaggi della CLI misti (clap resta in inglese) e codice meno uniforme
  rispetto a librerie e documentazione esterne.

## Conseguenze

- Le revisioni del codice segnalano commenti o messaggi non in inglese.
