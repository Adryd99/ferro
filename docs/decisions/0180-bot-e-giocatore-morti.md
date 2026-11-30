# ADR-0180: Bot e giocatore morti — il bot cade e perde hitbox ed evidenziazione, il giocatore resta fermo fino al round dopo

- Stato: Accettata
- Data: 2026-11-30
- Milestone: M9
- Precisa: [ADR-0170](0170-arma-danni-e-uccisioni-del-trainer.md) (le hitbox di un bersaglio morto
  non restano più) e [ADR-0172](0172-sessioni-round-difficolta-e-mappa.md) (il round rimette in
  piedi il bot)

## Contesto

ADR-0170 lasciava a un bot morto le sue hitbox ("resta fermo dove è caduto finché un round non lo
rimette in gioco"): in finestra il bot ucciso resta in piedi, rosso e con il contorno, e i colpi
che lo attraversano lo colpiscono ancora (un `Shot` sul bot senza danni), quindi chi gioca non
capisce subito che è morto e il muro dietro non riceve i fori. Il giocatore ucciso non spara più
(il grilletto toglie le pressioni di un tiratore morto, ADR-0170) ma si muove ancora. Il report di
M9 chiedeva: un bot morto cade o sparisce e perde le hitbox fino al round dopo; un giocatore
morto non si muove né spara fino al round dopo. Restano da decidere: cadere o sparire, dove tenere
ciò che il bot perde, in quale sistema e in quale punto del tick, come si torna in gioco.

## Decisione

**Il bot cade.** Nel tick della sua morte un bot (il bersaglio di un `Kill` che ha `Hitboxes`)
riceve il componente registrato `Fallen` (stato simulato: negli snapshot e negli hash, leggibile
dagli scenari) e perde:

- `Hitboxes`: lo sparo hitscan dell'engine prova solo le entità con hitbox (ADR-0120), quindi un
  colpo che passa dove stava il bot va al muro dietro (con il suo foro, ADR-0155);
- `Highlight`: il contorno segna solo i nemici vivi (design §6);
- `PoseHistory`: non c'è più nulla da colpire nelle pose passate.

`Fallen` tiene il tick della morte, la posa in piedi, il punto del pavimento su cui il bot si
ribalta, l'asse e le `Hitboxes` e l'`Highlight` tolti. Il bot si ribalta di 90° in 400 ms (52 tick
a 128 Hz, `FALL_MS`), con un'accelerazione da caduta (angolo = 90° × p², p = tick dalla morte /
durata), lontano da chi l'ha ucciso: la direzione è quella orizzontale dal killer al bot (all'indietro
rispetto al bot se il killer non ha posa o sta sulla sua verticale), l'asse è `su × direzione` e il
perno è sul pavimento 0,15 m oltre i piedi in quella direzione (metà della profondità del corpo),
così il corpo si posa sul pavimento invece di affondarvi. La posa di ogni tick si calcola dalla
posa in piedi (non per incrementi) con le funzioni di glam con `libm`: stessi bit su ogni
piattaforma. I figli (corpo, testa, arma) seguono con la propagazione delle trasformazioni
(ADR-0095) e il renderer interpola fra due tick come per ogni altra posa (ADR-0110).

Il sistema è `trainer_fall`, in `Gameplay` dopo `trainer_round_end` (che vede ancora il bot nel
tick dell'uccisione: le statistiche del round restano quelle di prima) e prima di
`trainer_feedback`. Un bot già caduto non cade di nuovo (un secondo `Kill` non arriva comunque:
ADR-0170).

**Il round lo rimette in piedi.** `trainer_round_start`, quando piazza il bot del round
(`place_bot`, ADR-0172), gli rende `Hitboxes` e `Highlight` di `Fallen` e toglie `Fallen` prima di
metterlo dietro la copertura, in piedi e con la salute piena. Fuori da una sessione niente lo
rialza: un bot del peek libero (il percorso, il range) resta a terra fino alla fine.

**Il giocatore morto resta fermo.** `trainer_dead_player`, in `PreUpdate` dopo `trainer_trigger`,
dà a ogni personaggio controllato dall'input con `Health` a 0 l'intento fermo (`MoveIntent` senza
movimento, salto, accovacciamento né camminata; lo yaw resta quello della visuale), come l'engine
fa per un personaggio senza visuale (ADR-0140): la fisica del tick lo ferma con l'attrito del
modello di movimento e, in aria, la gravità lo riporta a terra. Il grilletto toglie già le sue
pressioni di fuoco e di ricarica (ADR-0170). La visuale gira ancora: chi è morto può guardarsi
intorno mentre aspetta il round. Al round dopo `place_player` gli rende la salute e la regola
smette da sola.

**Ordine dei sistemi del trainer** (aggiorna la tabella di ADR-0170):

| Fase | Sistemi del trainer, in ordine |
|------|--------------------------------|
| `PreUpdate` | `trainer_session`, `trainer_trigger`, `trainer_dead_player` |
| `Gameplay` | `trainer_damage`, `bot_peek`, `bot_sight`, `bot_fire`, `trainer_stats`, `trainer_round_end`, `trainer_fall`, `trainer_feedback`, `trainer_sounds` |
| `Physics` | `trainer_round_start` |

## Alternative considerate

- **Bot che sparisce** (`MeshRenderer` tolti o il bot spostato sotto il pavimento): più semplice,
  ma chi gioca non vede dove e come è caduto il bersaglio, ed è il feedback più forte di
  un'uccisione dopo la scritta e il suono.
- **Ragdoll con la fisica** (corpi dinamici di rapier): un'animazione fisica per un bot di
  primitive, con i corpi da creare e distruggere a ogni round; la rotazione rigida basta.
- **Caduta solo visiva** (nel renderer, ADR-0007): la posa del bot è stato simulato (il peek la
  muove nella simulazione), e una caduta fuori dallo stato non si vedrebbe negli snapshot, negli
  scenari né in un replay.
- **Hitbox tenute e colpi ignorati sui morti**: servirebbe un filtro nello sparo dell'engine (che
  non conosce la salute), e il colpo non arriverebbe al muro dietro.
- **Giocatore fermato togliendo `InputControlled`**: lo toglierebbe anche dall'HUD e dagli
  scenari (che cercano la prima entità controllata) e dalla registrazione della visuale.

## Conseguenze

- Nuovo componente `Fallen` e nuovi sistemi `trainer_fall` e `trainer_dead_player`: cambiano gli
  hash di ogni scena in cui un bot muore (percorso con la sessione di M6, scenari, sessioni), da
  rimisurare su Windows e su Linux; gli hash della sessione di M6 si rigenerano come dice M6.md.
- Un colpo dopo l'uccisione attraversa il bot caduto: nei log è un `Shot` sul muro, non più sul bot.
- Test: unitari della caduta (direzione lontano dal killer, durata, posa finale sul pavimento,
  hitbox ed evidenziazione tolte e rese), del giocatore fermo (intento azzerato con lo yaw tenuto,
  il vivo non toccato); in una sessione del trainer: un colpo alla testa sul bot caduto non fa danni,
  il bot è a terra dopo 52 tick e di nuovo in piedi con le hitbox al round dopo; il giocatore ucciso
  dal bot non si muove con W premuto e non spara fino al round dopo.
