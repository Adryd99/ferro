# ADR-0002: Contratto della CLI — `--json`, errori, codici di uscita

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M0
- Precisata da: [ADR-0099](0099-comandi-della-cli-per-i-contenuti.md) (`error.diagnostics`, tipo `test_failed`), [ADR-0131](0131-comandi-della-cli-per-gli-asset.md) (tipo `tool`: uno strumento esterno, Blender, manca o fallisce)
- Precisata da: [ADR-0111](0111-comandi-di-render-offscreen.md) (tipo `gpu_unavailable`, codice 3)

## Contesto

Il design (§9) vuole output leggibile di default, `--json` per l'agente e codici di uscita
significativi (0 ok, 1 errore utente o validazione, 2 test fallito, 3 errore interno). Clap
termina con 2 sugli errori di riga di comando, che in Ferro significherebbe "test fallito".

## Decisione

- **stdout** contiene solo il risultato del comando. Con `--json` è **un solo documento JSON**:
  - successo: `{"ok": true, "command": "<nome>", "data": {...}}`
  - fallimento: `{"ok": false, "command": "<nome>"|null, "error": {"kind": "...", "exit_code": N, "message": "..."}}`
- **stderr** contiene i log (`tracing`): testo compatto di default, **JSON Lines** con `--json`.
  `--log-level error|warn|info|debug|trace` (default `info`). Con `--json` anche i panic
  finiscono nel log come evento JSON, così lo stream resta analizzabile.
- **Codici di uscita**: 0 ok; 1 utente/validazione (inclusi tutti gli errori di parsing della
  riga di comando e `ferro` senza argomenti); 2 test/scenario/golden fallito; 3 errore interno
  (inclusi i panic, intercettati con `catch_unwind`). `--help` e `--version` escono con 0.
- `ferro --version` stampa `ferro <versione>`; con `--json` restituisce nome, versione, OS,
  architettura, profilo e feature attive.
- Errori di validazione (da M2): `kind: "validation"` e un array `diagnostics` i cui elementi
  hanno `file`, `line`, `column`, `field`, `expected`, `found`, `message` (principio 6).
- Gli artefatti di un'esecuzione vanno in `--out` (default `out/`): `run.json`,
  `events.jsonl`, `metrics.jsonl`, snapshot e PNG (design §9, da M1/M2).
- Ogni nuovo comando aggiunge un test end-to-end in `crates/ferro_cli/tests/` che controlla
  testo, JSON e codice di uscita.

## Alternative considerate

- Lasciare a clap i suoi codici di uscita: incompatibile con il contratto del design.
- Un flag separato `--log-format`: un solo `--json` è più semplice da usare per l'agente.

## Conseguenze

- `crates/ferro_cli/src/output.rs` è l'unico punto che stampa su stdout.
- I comandi restituiscono `Result<Exit, Failure>`; nessun comando chiama `std::process::exit`.
