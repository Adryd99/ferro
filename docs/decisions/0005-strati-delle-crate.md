# ADR-0005: Strati delle crate e test di architettura

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M0

## Contesto

Il design (§3) vuole crate piccole a strati, in cui ogni crate dipende solo da quelle sotto di
lei, e collegamenti solo tramite componenti ed eventi. La regola va resa verificabile.

## Decisione

Strati (una crate può dipendere solo da crate di uno strato **strettamente inferiore**):

| Strato | Crate |
|--------|-------|
| 0 | `ferro_core`, `ferro_macros` (derive dei componenti, aggiunta in M1) |
| 1 | `ferro_ecs` |
| 2 | `ferro_scene`, `ferro_assets`, `ferro_physics`, `ferro_audio`, `ferro_input` |
| 3 | `ferro_render` |
| 4 | `ferro_ui` |
| 5 | `ferro_app` |
| 6 | `ferro_testkit` |
| 7 | `games/*` |
| 8 | `ferro_cli` |

- Crate dello stesso strato non si conoscono: per esempio `ferro_physics` non sa che esistono
  il renderer o l'audio. I dati condivisi (trasformazioni, percorsi degli asset, righe di debug)
  vivono in `ferro_core` o `ferro_ecs`; i sistemi che collegano due sottosistemi stanno in
  `ferro_app` o nel gioco.
- `ferro_cli` sta in cima e collega i giochi (`games/*`): così `ferro sim`/`run` conoscono i
  componenti del gioco senza che l'engine contenga logica di gioco.
- `ferro_testkit` può essere dev-dependency di qualsiasi crate (golden, scenari).
- Il test `crates/ferro_cli/tests/layering.rs` legge `cargo metadata` e fallisce se una
  dipendenza viola gli strati o se una crate non ha strato. Una crate nuova si aggiunge alla
  tabella del test e a questo ADR.

## Alternative considerate

- Solo una regola scritta: con più agenti in parallelo una dipendenza sbagliata passerebbe
  inosservata.

## Conseguenze

- `cargo test --workspace` blocca le violazioni in locale e in CI.
