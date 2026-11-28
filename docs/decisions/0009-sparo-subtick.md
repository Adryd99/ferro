# ADR-0009: Sparo sub-tick

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M0 (vale da M6)
- Precisata da: [ADR-0050](0050-input-binding-e-frame.md) (tick mostrato di un clic: `ticks_behind` e `alpha`)
- Precisata da: [ADR-0120](0120-sparo-hitscan-sub-tick.md) (storia delle pose, posa e occhio mostrati, evento `Shot`)

## Contesto

L'input si applica al tick (128 Hz, quindi fino a ~7,8 ms di quantizzazione), mentre la
visuale ruota anche tra un tick e l'altro per non aggiungere latenza (design §8). Se lo sparo
usasse la mira di fine tick, il colpo non partirebbe dove il giocatore vedeva il mirino al
momento del clic: per un trainer di mira è un errore misurabile.

## Decisione

- La registrazione di un tick (`*.input.ron`) contiene il delta mouse totale del tick e, per
  ogni pressione di `Fire`, un **campione sub-tick**: la frazione del tick trascorsa al clic,
  il delta mouse accumulato fino al clic e il fattore `alpha` di interpolazione mostrato in
  quel momento.
- La simulazione calcola il raggio dello sparo con la rotazione parziale fino al clic e prova
  le hitbox nelle posizioni interpolate con quell'`alpha` (ciò che il giocatore vedeva), poi
  completa la rotazione a fine tick.
- È deterministico: tutto arriva dalla registrazione, anche in headless e nei replay.

## Alternative considerate

- Sparo al tick con la mira di fine tick: semplice ma ingiusto per un trainer.
- Tick rate più alto: costa CPU e non elimina il problema.

## Conseguenze

- Il formato di registrazione e il test con hitbox interpolate si implementano in M6;
  le statistiche del trainer (errore di mira al peek) usano gli stessi campioni.
