# Decisioni di architettura (ADR)

Una decisione per file, numerata (`NNNN-titolo.md`). Il design originale è in
[../design.md](../design.md) e non si modifica: ciò che lo cambia o lo precisa è scritto qui
**prima** di implementarlo (design §12, istruzione 6). In caso di conflitto tra semplicità e
generalità si sceglie la semplicità e si annota l'alternativa (istruzione 7).

Stati: **Proposta** (da decidere), **Accettata**, **Sostituita da ADR-NNNN**.

## Modello

```markdown
# ADR-NNNN: Titolo

- Stato: Accettata
- Data: AAAA-MM-GG
- Milestone: Mx

## Contesto
Perché serve decidere; cosa dice il design.

## Decisione
Cosa si fa, in modo verificabile.

## Alternative considerate
Cosa si è scartato e perché.

## Conseguenze
Cosa cambia per il codice, i test, la CI e il lavoro dell'agente.
```

## Indice

| ADR | Titolo | Stato |
|-----|--------|-------|
| [0001](0001-feature-additive.md) | Feature additive al posto di `headless` | Accettata |
| [0002](0002-contratto-cli.md) | Contratto della CLI: `--json`, errori, codici di uscita | Accettata |
| [0003](0003-toolchain-e-linker.md) | Toolchain bloccata e linker | Accettata |
| [0004](0004-lingua.md) | Lingua di codice e documentazione | Accettata |
| [0005](0005-strati-delle-crate.md) | Strati delle crate e test di architettura | Accettata |
| [0006](0006-sviluppo-parallelo.md) | Sviluppo in parallelo, ordine delle milestone, autonomia | Accettata |
| [0007](0007-stato-simulato.md) | Cosa entra nello stato simulato: hitbox, animazione, particelle | Accettata |
| [0008](0008-golden-lavapipe.md) | Golden image canoniche su lavapipe con Mesa bloccata | Accettata |
| [0009](0009-sparo-subtick.md) | Sparo sub-tick | Accettata |
| [0010](0010-ecs-storage-query-eventi-comandi.md) | ECS: entità, storage, query, nomi, eventi e command buffer | Accettata |
| [0011](0011-reflection-snapshot-hash.md) | Registro di reflection, snapshot e hash dello stato | Accettata |
| [0012](0012-rng-deterministico.md) | RNG deterministico e sotto-stream per sistema | Accettata |
| [0013](0013-game-loop-fasi-passo-fisso.md) | Game loop: app, fasi, ordine del tick, passo fisso e runner headless | Accettata |
| [0014](0014-output-esecuzione-ferro-sim.md) | Output di un'esecuzione e comando `ferro sim` | Accettata |
