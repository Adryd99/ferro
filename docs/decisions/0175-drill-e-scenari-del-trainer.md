# ADR-0175: Drill e scenari del trainer — un angolo per scena, tick noti per costruzione

- Stato: Accettata
- Data: 2026-11-29
- Milestone: M9
- Precisata da: [ADR-0200](0200-screenshot-degli-scenari.md) (il runner cattura gli screenshot di `shots`)

## Contesto

Il design (§12) vuole per il trainer "scenari con bot scriptati e input registrati per ogni
comportamento", che girano con `ferro scenario --all` e nei test (ADR-0160). Un comportamento del
trainer si verifica a tick precisi: dove sta il bot mentre sbuca, quando lo si vede, quando spara,
quanto vale una reazione. Ma uno scenario prende tutti i parametri dalla sua scena (ADR-0072: niente
override), e la mappa di allenamento gioca una sessione estratta dal seed (angolo, peek, pause,
reazione): i tick di un round dipendono da ogni estrazione prima. Restano da decidere: su quali
scene girano gli scenari, come si rendono noti i tick, come si confrontano valori `f32`, come si
scrive una sessione intera deterministica e cosa manca al runner.

## Decisione

**Drill** (`scenes/drills/*.ron`): scene di un solo angolo, tutte con la stessa geometria — un
pavimento 8 × 8 m, una copertura di 2 m da x = −3,8 a −1,8 intorno a z = −4, la partenza del
giocatore nell'origine che guarda verso −Z, l'angolo 1,2 m dietro la copertura (−2,75; −5,2) con
il bot che esce alla sua sinistra (+X) — e una sessione di un round scritta nella scena, con il
figlio `difficulty` istanza di un preset e **valori liberi** che fissano ciò che sarebbe estratto:

| Drill | Preset | Valori liberi |
|-------|--------|---------------|
| `wide` | `easy` | solo wide, 500 ms in copertura e allo scoperto |
| `jiggle` | `medium` | solo jiggle, 500 ms in copertura |
| `shoulder` | `hard` | solo shoulder, 500 ms in copertura e allo scoperto |
| `hold` | `pro` | solo hold, 500 ms in copertura |
| `duel` | `medium` | hold, 500 ms, reazione 250 ms, precisione 1, 100 danni |

Con 500 ms di attesa prima della sessione e in copertura il round parte al tick 64 e il bot esce
dal tick 128. Le velocità dei preset fanno passi per tick che sono frazioni binarie (3/128,
9/256, 11/256, 27/512 m), quindi le posizioni sono esatte in `f32` e si calcolano a mano; la testa
si vede quando il bot è fuori più di 0,52 m (la linea dall'occhio passa lo spigolo posteriore
della copertura). Gli altri campi restano quelli del preset: gli stessi drill dicono che il preset
arriva al bot del round.

**Scenari** (`scenarios/`, nomi diversi da quelli degli esempi dell'onda del tooling):

| Scenario | Scena | Cosa verifica |
|----------|-------|---------------|
| `bot_dies_to_headshot` | percorso | l'esempio del design §9 com'è scritto: `Kill` di `player`, `Health.current == 0` |
| `body_shot_does_not_kill` | percorso | un colpo al corpo toglie 40 punti e non uccide |
| `fire_interval_and_reload` | percorso | un colpo ogni 13 tick, la ricarica con R, nessun colpo durante la ricarica |
| `peek_wide`, `peek_jiggle`, `peek_shoulder`, `peek_hold` | drill | fase, distanza e posizione a tick noti, il tick in cui la testa si vede o il fatto che non si vede |
| `preset_easy`, `preset_medium`, `preset_hard`, `preset_pro` | drill | i valori del preset con quelli liberi e i parametri del round in tick |
| `bot_kills_passive_player` | `duel` | il bot spara e uccide al tick della sua reazione |
| `stats_scripted_kill` | `duel` | reazione, tempo per uccidere, primo colpo ed errore del mirino noti per costruzione (ADR-0173) |
| `round_first_tick` | `duel` | il round è piazzato alla fine del tick prima (ADR-0172): visuale e camera dritte già nello stato del tick 63, `look_at` e sparo del tick 64 dalla partenza, nella copertura e non nel pavimento guardato prima |
| `standard_session` | mappa | una sessione standard intera: uccisioni, una morte, timeout e il riepilogo |

**Valori `f32`.** Lo stato in JSON scrive ogni `f32` con il decimale più corto che si rilegge
uguale (`0.474609375` diventa `0.47460938`), e le espressioni confrontano in `f64` (ADR-0071):
gli scenari confrontano con `==` solo valori il cui decimale corto è esatto (`0.75`, `1.8`), e
con un intervallo stretto tutti gli altri.

**La sessione intera.** `standard_session` gioca la sessione standard della mappa con uno script
di `look_at` e `Fire` alla testa del bot 10 tick dopo che si è vista, in ogni round tranne il
terzo, il sesto e il nono. I tick dello script seguono la sessione: un test ignorato
(`tests/scenarios.rs`, `generate_the_multi_round_session_script`) li riscrive round per round con
il runner, e va rieseguito quando cambiano la mappa, la sessione standard, il preset medio o i
sistemi del trainer.

**Test.** `tests/scenarios.rs` esegue con il runner ogni scenario della cartella (anche quelli
delle altre onde), vuole che passino senza avvisi e fissa l'hash dello stato finale di quelli del
trainer; la sessione intera gira due volte con gli stessi hash a ogni tick (catena fissata). Hash
uguali su Windows e Linux.

## Alternative considerate

- **Scenari sulla mappa di allenamento** con i tick trovati in un'esecuzione: ogni estrazione in
  più o in meno nello stream della sessione li sposta tutti, e un peek appare in un round a caso.
- **Un campo `peek` in `Angle`** per forzare il peek di un angolo, una scena con quattro angoli:
  una funzione del gioco che servirebbe solo ai test.
- **Una registrazione** (`Recording`) per la sessione intera: i count del mouse valgono per lo stato
  in cui sono stati presi; uno script di `look_at` resta leggibile e mira dove è il bot.
- **Override nello scenario** (un `set` come `ferro sim --set`): eviterebbe le scene di soli
  parametri, ma il formato di ADR-0072 non li ha; richiesto all'onda del tooling.

## Conseguenze

- Cinque scene nuove, quindici scenari. I conteggi dei file di `ferro validate` nei test della
  CLI cambiano con loro (valori fissati aggiornati); `ferro scenario --all` sul trainer li esegue
  tutti.
- Al runner servirebbero: override dei componenti nello scenario, un'aspettativa di assenza
  (`NoEvent`, oggi si prova con lo stato: munizioni, salute) e la cattura degli screenshot
  (`shots` è ancora `skipped`, ADR-0160).
