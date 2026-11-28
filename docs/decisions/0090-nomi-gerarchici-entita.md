# ADR-0090: Nomi gerarchici delle entità

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M2

## Contesto

ADR-0010 vieta `/` nei nomi delle entità (`[A-Za-z_][A-Za-z0-9_]*`, al più 64 caratteri) e lo
lascia libero per i percorsi come `bot_1/head` degli scenari (ADR-0072). In M2 i figli di un
prefab (design §5: `children: [ (name: "weapon", prefab: "prefabs/rifle.ron") ]`) diventano
entità separate, e servono nomi stabili e unici anche per loro, da usare in scenari, `ferro
inspect --entity` e `--set`: il nome naturale è quello del genitore più quello del figlio,
`bot_1/weapon`, la stessa forma che lo scenario del design scrive per la testa (`bot_1/head`).

## Decisione

- Un nome di entità è una sequenza di **segmenti** separati da `/`; ogni segmento segue la
  regola di ADR-0010 (`[A-Za-z_][A-Za-z0-9_]*`, da 1 a 64 caratteri, `MAX_NAME_SEGMENT_LEN`) e il
  nome intero ha al più **255 caratteri** (`MAX_NAME_LEN`). Esempi validi: `bot_1`,
  `bot_1/weapon`, `range/bot_1/weapon/muzzle`; non validi: `/bot`, `bot/`, `bot//x`, `bot/1x`,
  `bot 1`.
- I nomi piatti restano esattamente come prima (stessi limiti, stessi motivi di errore per i
  caratteri non ammessi e la cifra iniziale); i messaggi dicono quale segmento è sbagliato.
- La gerarchia è **solo nel nome**: l'ECS non deduce relazioni da `/` (il legame tra figlio e
  genitore è un componente della scena, M2) e l'unicità vale per il nome intero. `Name::parent()`
  dà il nome fino all'ultimo `/` e `Name::validate()` controlla la regola senza un mondo (per
  `ferro validate`).
- Negli scenari `look_at: "bot_1/head"` indica prima l'entità con quel nome, se esiste;
  altrimenti, come in ADR-0072, l'entità `bot_1` e la parte `head` (hitbox) che risolve il
  runner.

## Alternative considerate

- Nomi figli piatti (`bot_1_weapon`): collisioni con nomi scritti a mano e nessun modo di
  risalire al genitore dal nome.
- Separatore `.`: si confonde con i percorsi dei campi (`Health.current`) nella CLI.
- Limite solo per segmento: un nome profondo potrebbe crescere senza limite nei log e nella
  CLI; 255 caratteri bastano per quattro livelli di nomi lunghi.

## Conseguenze

- `NameIndex::check` (spawn, insert, comandi, ripristino da snapshot) applica la nuova regola;
  i nomi validi prima restano validi.
- Scene e prefab chiamano i figli `<genitore>/<figlio>`; uno scenario o la CLI li citano così.
- ADR-0010 riceve la riga "Precisata da: ADR-0090".
