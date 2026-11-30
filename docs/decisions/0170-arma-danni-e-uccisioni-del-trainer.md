# ADR-0170: Arma, danni e uccisioni del trainer — dati di gioco come prefab, grilletto, ordine dei sistemi

- Stato: Accettata
- Data: 2026-11-29
- Milestone: M9
- Precisata da: [ADR-0173](0173-statistiche-del-trainer.md) (`trainer_stats` prima di `trainer_round_end` in `Gameplay`)
- Precisata da: [ADR-0180](0180-bot-e-giocatore-morti.md) (un bot morto cade e perde le hitbox fino al round dopo, un giocatore morto resta fermo; ordine dei sistemi aggiornato)

## Contesto

Il design (§12) vuole il trainer angoli come gioco completo; ADR-0120 ha dato lo sparo hitscan
sub-tick dell'engine (`Hitscan`, evento `Shot` per **ogni** pressione dell'azione di fuoco) e ha
lasciato al gioco "cadenza, munizioni e danni". Lo scenario d'esempio del design (§9) chiede che
`Event(kind: "Kill", by: "player", ...)` e `At(entity: "bot_1", check: "Health.current == 0")`
funzionino così come sono scritti. Restano da decidere:

- come entrano nel mondo i file di gioco del trainer (arma, preset di difficoltà, sessioni, ADR-0172):
  un `Game` ha solo `setup(&mut AppBuilder)` e non conosce la cartella dei contenuti, e le app
  di ogni comando (`ferro sim`, `ferro scenario`, `ferro run`) nascono da `Game::scene_app_with`;
- dove sta il limite di cadenza e munizioni, visto che `gameplay_fire_hitscan` spara ogni
  pressione e un `Shot` nel log deve essere uno sparo davvero partito;
- la forma dei danni, degli eventi `Damage` e `Kill` e il loro posto nel tick.

## Decisione

**Dati di gioco come prefab.** Un file di gioco del trainer è un prefab con il componente che
lo descrive: `weapons/rifle.ron` è `Prefab(components: { "Weapon": (...) })`, e così i preset di
difficoltà e le sessioni (ADR-0172). Chi lo usa lo istanzia come **entità figlia**: il prefab del
giocatore ha il figlio `(name: "weapon", prefab: "weapons/rifle.ron")`, cioè l'entità
`player/weapon` con `Weapon` e `Attachment` verso il giocatore. Il caricatore delle scene li legge
già (diagnostiche con file, riga e campo, ADR-0094), `ferro validate` li controlla come prefab,
`ferro schema Weapon` ne dà lo schema, gli `overrides` cambiano solo i campi scritti (ADR-0091) e
la ricarica a caldo li segue come dipendenze (ADR-0098): nessuna modifica dell'engine. Un'arma
figlia è anche il posto naturale del suo modello quando arriverà (M7/M8).

**Arma** (`Weapon`, componente registrato, definizione letta dal file):

| Campo | Significato |
|-------|-------------|
| `damage` | danni di un colpo al corpo (intero) |
| `multipliers` | moltiplicatore per parte di hitbox (`{"head": 4.0, "legs": 0.85}`); una parte non elencata usa il `damage_multiplier` della hitbox colpita (ADR-0040) |
| `fire_interval_ticks` | tick fra due spari (almeno 1): uno sparo al tick T, il prossimo dal tick T + intervallo |
| `magazine` | colpi per caricatore (almeno 1) |

`fire_interval_ticks` e `magazine` sono `NonZeroU32`: un file con 0 **non si carica**, e il
caricatore delle scene, quindi `ferro validate` e ogni comando, dice file, riga, colonna e campo
(`weapons/w.ron:6:23: error: Expected a nonzero u32 ... (field
`components.Weapon.magazine`, ...)`); lo schema dice `minimum: 1`. I valori che si leggono ma
l'arma non può usare (un moltiplicatore negativo o non finito: `Weapon::problems`) fermano una
sessione all'avvio (ADR-0172) e, in ogni scena, il grilletto li scrive nel log come errore,
con il nome dell'arma, quando le dà il suo stato (una volta).
| `reload_ticks` | durata della ricarica in tick |
| `reserve` | `Infinite` oppure `Rounds(n)`: colpi di riserva oltre al caricatore |
| `reload_action` | l'azione `Button` che ricarica (default `Reload`, tasto R nei binding del trainer) |

I danni di un colpo sono `round(damage × moltiplicatore)` (arrotondamento IEEE, uguale ovunque).
Il fucile del trainer è il Vandal di Valorant al tick rate di 128 Hz: 40 al corpo, testa × 4
(160, un colpo uccide un bot da 150), gambe × 0,85 (34), intervallo di 13 tick (9,85 colpi al
secondo), 25 colpi, ricarica di 320 tick (2,5 s), riserva infinita.

**Stato dell'arma** (`WeaponState`, registrato, sulla stessa entità): `ammo`, `reserve`
(`None` se infinita), `next_fire` (primo tick in cui può partire uno sparo) e `reload_until`
(tick in cui finisce una ricarica in corso). Il sistema lo aggiunge con il caricatore pieno al
primo tick in cui vede l'arma; scene e prefab non lo scrivono. Gli spari partiti si contano nelle
statistiche della sessione (ADR-0173).

**Grilletto nel trainer, senza aggancio dell'engine.** `trainer_trigger` (fase `PreUpdate`, prima
dello sparo dell'engine, che è il primo sistema di `Gameplay`) guarda, per ogni tiratore
controllato (`InputControlled` + `Hitscan`) con un'arma figlia, le pressioni dell'azione di fuoco
del tick in ordine cronologico e **toglie dall'`InputFrame`** quelle che l'arma non può sparare:
tiratore morto (`Health` a 0), ricarica in corso, caricatore vuoto, tick prima di `next_fire`.
Con intervallo di almeno un tick parte al più una pressione per tick. Per ogni pressione tenuta
scala un colpo e fissa `next_fire`; il caricatore vuoto con riserva avvia la ricarica
automatica. Una pressione di `reload_action` avvia la ricarica (caricatore non pieno, riserva non
vuota, nessuna ricarica in corso); all'inizio del tick di `reload_until` il caricatore si riempie
dalla riserva. Così `gameplay_fire_hitscan` spara esattamente gli spari partiti e ogni `Shot` nel
log è uno sparo vero. Le pressioni tolte restano nella registrazione dell'input (`input_record`
gira prima, nella fase `Input`), quindi un replay le ripresenta e il grilletto le toglie di
nuovo: è deterministico. Un tiratore senza arma figlia non è limitato (ogni pressione spara, come
nell'engine) e i suoi colpi non fanno danni.

**Danni e uccisioni.** `trainer_damage` (fase `Gameplay`, subito dopo `gameplay_fire_hitscan`)
legge gli `Shot` del tick nell'ordine di invio: un colpo su una hitbox (`part` non nullo) di
un'entità viva con `Health`, sparato da un tiratore con un'arma figlia, toglie i danni dell'arma a
`Health.current` (che da `None`, salute piena, diventa un numero; mai sotto 0) e invia `Damage`;
se la salute arriva a 0 invia anche `Kill`. Un bersaglio già a 0 non riceve danni né una seconda
uccisione; le sue hitbox restano (un bot morto resta fermo dove è caduto finché un round non lo
rimette in gioco, ADR-0172).

| Evento | Campi | Log (`entity`, `by`) |
|--------|-------|----------------------|
| `Damage` | `by`, `target`, `part`, `amount`, `health` (rimasta), `tick` | bersaglio, chi colpisce |
| `Kill` | `by`, `target`, `part` (`null` per i colpi dei bot), `tick` | vittima, chi uccide |
| `ReloadStarted` | `by` (tiratore), `weapon`, `tick`, `until` | arma, tiratore |

Anche i colpi dei bot sul giocatore passano da `Damage` e `Kill` (ADR-0171). Il giocatore ha la
sua `Health` nel prefab (100, come in Valorant senza armatura) e muore come i bot.

**Ordine dei sistemi del trainer** (dopo quelli dell'engine di ogni fase, ADR-0121):

| Fase | Sistemi del trainer, in ordine |
|------|--------------------------------|
| `PreUpdate` | `trainer_session` (ADR-0172), `trainer_trigger` |
| `Gameplay` | `trainer_damage`, `bot_peek`, `bot_sight`, `bot_fire` (ADR-0171), `trainer_stats` (ADR-0173), `trainer_round_end` (ADR-0172) |
| `Physics` | `trainer_round_start` (ADR-0172), dopo i sistemi della fisica |

Gli spari del giocatore di un tick si risolvono prima di quelli dei bot: un bot ucciso nel tick
non spara più in quel tick.

## Alternative considerate

- **Formati propri del gioco** (`Weapon(...)` alla radice) letti da una funzione del gioco: il
  gioco non riceve la cartella dei contenuti e `ferro validate` non può registrare formati di un
  gioco. Servirebbe un aggancio dell'engine (richiesto: un caricatore di contenuti per gioco in
  `Game` e una tabella di formati per `ferro validate`); i prefab funzionano oggi.
- **Arma scritta per intero nel prefab del giocatore**: niente file d'arma, che il design e il
  trainer vogliono (più armi, stessi bot).
- **Limite di cadenza dopo lo sparo**, scartando gli `Shot` in eccesso: il log conterrebbe spari
  mai partiti. **Disattivare `Hitscan`** (azione di fuoco cambiata o componente tolto): toglie
  anche la storia delle pose del tiratore (ADR-0120) e non limita due pressioni nello stesso tick.
  **Un aggancio nell'engine** (un componente che `gameplay_fire_hitscan` consulta prima di sparare)
  è la soluzione pulita e va richiesto; finché manca, il grilletto toglie le pressioni dal frame.
- **Moltiplicatori solo nelle hitbox**: le armi vere hanno moltiplicatori diversi (testa × 4 del
  Vandal, × 1,7 dell'Operator); **solo nell'arma**: i `damage_multiplier` delle hitbox del bot
  resterebbero dati morti. L'arma vince per le parti che elenca.
- **Bot morti tolti dal mondo**: il round dovrebbe ricrearli da un prefab, che a runtime non si
  istanzia; restano e il round li rimette a posto.

## Conseguenze

- Il prefab del giocatore ha `Health` e il figlio `weapon`: il percorso del controller FPS
  (`scenes/fps_course.ron`) cambia comportamento. Nella sessione di M6 il primo colpo alla testa
  (tick 36) uccide `bot_1` e la pressione del tick 40 cade nell'intervallo dell'arma: restano gli
  spari dei tick 36 e 520. Gli hash della sessione (`course_session.hashes.jsonl`) si rigenerano
  come dice M6.md; il test end-to-end della CLI che elenca gli spari della sessione
  (`crates/ferro_cli/tests/replay.rs`) ha i due spari che restano, e i binding minimi dei test di
  `ferro validate` hanno `Reload`, che gli scenari del trainer premono.
- I binding del trainer hanno l'azione `Reload` (tasto R): l'hash dei binding cambia e la
  registrazione della sessione di M6 si riscrive con `FERRO_RECORDING_BLESS=1`.
- Richiesta all'engine: un aggancio per limitare gli spari di `gameplay_fire_hitscan` senza
  modificare l'`InputFrame`, e un caricatore di file di gioco con la loro validazione.
- Test: unitari del grilletto (intervallo, caricatore, ricarica automatica e a comando, riserva
  finita e infinita, tiratore morto, tiratore senza arma, valori che l'arma non può usare scritti
  nel log una volta) e dei danni (moltiplicatori dell'arma e della hitbox, uccisione una sola
  volta, bersaglio morto ignorato); un file d'arma con caricatore vuoto che non si carica, con la
  sua posizione; l'esempio del design sul trainer (`Kill` di `player`, `Health.current == 0`).
