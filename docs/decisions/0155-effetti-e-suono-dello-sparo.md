# ADR-0155: Effetti e suono dello sparo — `ShotEffects`, stato di presentazione degli spari, fori e richiesta del suono

- Stato: Accettata
- Data: 2026-11-29
- Milestone: M8 (parte ECS)
- Precisata da: [ADR-0156](0156-effetti-del-trainer-e-dod-di-m8.md) (effetti e suono dello sparo
  del trainer, scenario e verifica della DoD di M8)

## Contesto

Ogni sparo hitscan è un evento `Shot` (ADR-0120) con tiratore, entità e parte colpite, punto,
normale, distanza, tick, frazione del tick al clic e raggio (l'occhio dove lo schermo lo mostrava
e la direzione della mira). La DoD di M8 (design §11) vuole uno sparo con fiammata, decal,
scintille e suono verificati da screenshot e log degli eventi; ADR-0152 ha fissato le convenzioni
degli effetti di riferimento (fiammata e tracciante con −Z verso il bersaglio, impatti e sangue con
+Y lungo la normale, tracciante a 250 m/s tolto quando il proiettile arriva, impatti e foro a quel
momento, un'istanza per sparo con `with_seed(numero dello sparo)` tolta dopo `end_time`) e ADR-0153
l'anello dei fori, "una risorsa non registrata riempita dagli eventi `Shot`". Gli effetti sono solo
visivi (ADR-0007), il suono passa dalle richieste dell'audio (ADR-0063). Restano da decidere: dove
si scrive quali effetti e quale suono ha un'arma, chi legge gli spari a ogni tick anche quando non
si disegna (le catture di `ferro render` ai tick T vedono solo lo stato dopo T, non gli eventi dei
tick prima), dove sta la bocca dell'arma, i tempi, i seed e come si libera lo stato.

## Decisione

**`ShotEffects`** (componente di `ferro_scene`, registrato con i contenuti dell'engine accanto a
`Decal`, sul tiratore accanto a `Hitscan`): come appare e come suona ogni sparo.

```ron
"ShotEffects": (
    muzzle: ["particles/muzzle_flash.ron"],       // alla bocca, −Z lungo lo sparo
    muzzle_offset: (0.12, -0.1, -0.5),            // m, assi della visuale: +X destra, +Y su, −Z avanti
    tracer: "particles/tracer.ron",               // dalla bocca al punto colpito
    tracer_speed: 250.0,                          // m/s: quando arriva il proiettile
    impact: ["particles/impact_sparks.ron", "particles/dust.ron"], // sul mondo, +Y la normale
    blood: ["particles/blood.ron"],               // su una hitbox (un personaggio)
    hole: (size: 0.07, roughness: 0.95),          // foro sul mondo, `BulletHole`
    sound: "sounds/rifle_shot.ron",               // l'evento sonoro di ogni sparo
)
```

- Default: nessun effetto, `muzzle_offset` (0, 0, 0) (la bocca è l'occhio), `tracer_speed` 250 (la
  velocità di `particles/tracer.ron`), nessun foro, nessun suono. Al più 8 file per lista.
- `BulletHole { image: Cell(BulletHole), size: 0.07, color, opacity, roughness: None,
  normal_strength: 1, fade }`: gli stessi campi e limiti di `Decal` (ADR-0154), con un box cubico di
  lato `size`; senza `lifetime` un foro resta finché l'anello non lo sovrascrive.
- Limiti: `muzzle_offset` finito, `tracer_speed` finito e positivo, quelli del foro; il caricatore
  li segnala nel punto del file, l'estrazione li ricontrolla.

**Il sistema `gameplay_shot_effects`** (`ferro_app::gameplay`, fase `PostUpdate`, subito dopo
`propagate_transforms`: lo aggiunge `add_gameplay`, quindi viene prima dei sistemi `PostUpdate` del
gioco e di quelli dell'audio) legge gli `Shot` del tick inviati fino a lì (quelli dello sparo
dell'engine e di ogni sistema del gioco prima di `PostUpdate`), in ordine di invio. Per ognuno
il cui tiratore ha `ShotEffects`:

- **numero** `n`: gli spari con effetti visti finora (contatore `u32` dello stato, sotto): il seed
  di ogni istanza dello sparo (ADR-0150);
- **tempo** `s = (tick + at) / rate`, la base di ADR-0154: la fiammata compare nel primo frame che
  mostra il momento del clic;
- **bocca**: l'occhio dello sparo (`origin`) più `muzzle_offset` negli assi della visuale ricavati
  da `direction` (destra = `direction × +Y`, su = destra × `direction`; per uno sparo verticale
  destra = +X), cioè dove lo schermo mostrava l'arma al clic; gli effetti restano lì nel mondo, non
  seguono l'arma;
- **bersaglio**: il punto colpito, oppure per un colpo mancato la fine della portata
  (`Hitscan::range_m`, 100 m senza un'arma valida); il tracciante va dalla bocca al bersaglio e
  non c'è se il bersaglio è più vicino della bocca;
- **arrivo** `a = s + |bersaglio − bocca| / tracer_speed` per un colpo andato a segno (anche senza
  file di tracciante): lì il tracciante si toglie e partono impatti, sangue e foro; un colpo mancato
  non ha arrivo e il tracciante vive il suo effetto;
- **mondo** (`entity` senza `part`): gli effetti `impact` sulla superficie (normale nulla, raggio
  partito dentro un volume: −`direction`) e il foro nell'anello con `start_time = a`, ruotato di
  `n × 137,5°` attorno alla normale perché i fori non siano tutti uguali; **hitbox** (`part`): gli
  effetti `blood`; i personaggi non ricevono decals (`receive_decals: false`, ADR-0153);
- **suono**: `PlaySound(sound).with_emitter(tiratore).at(origin)` nello stesso tick, quindi
  `audio_requests` lo esegue e il log ha la riga `PlaySound` e la riga sonora `SoundPlayed` del
  tick dello sparo (ADR-0063). È una richiesta della simulazione come quelle del gioco: prende un
  numero di sequenza degli eventi, quindi l'hash di una sessione con un suono di sparo cambia
  rispetto a una senza; la variazione dipende da tick, tiratore e suono (ADR-0061).

**Stato di presentazione** (`ShotEffectsState`, risorsa **non registrata**: mai in snapshot né
hash, ADR-0007): i record degli ultimi `MAX_SHOT_RECORDS` (64) spari (numero, tick, tempi, bocca,
direzioni, impatto e file degli effetti, copiati al momento dello sparo), l'anello dei fori
(`DecalRing` da 256, ADR-0153) e il contatore. Lo scrive solo il sistema, lo legge l'estrazione;
lo stato è lo stesso con o senza frame disegnati, quindi una cattura al tick T vede gli spari dei
tick prima. Si svuota quando il tempo torna indietro (un tick non successivo all'ultimo visto: un
`App::restore` a uno snapshot precedente; gli spari di un'altra linea del tempo non si mostrano) e
un mondo ricostruito (ricarica a caldo, ADR-0098) ne ha uno nuovo e vuoto.

**Estrazione** (ADR-0154): per ogni record, dal più vecchio, le istanze cominciate e non finite,
ognuna `with_seed(n)`: `muzzle` lungo lo sparo dalla bocca da `s`, il tracciante lungo il suo
raggio da `s` fino all'arrivo (o fino al suo `end_time` per un colpo mancato), `impact` o `blood`
sulla superficie da `a`, tolte dopo `ParticleEffect::end_time`. Un effetto di sparo in ciclo (senza
fine) è un errore `tiratore:ShotEffects.campo` e non si disegna; un file che non si carica è un
errore con le diagnostiche, segnalato una volta per frame. L'anello va in
`RenderScene::bullet_holes` così com'è; il primo foro carica l'atlas (ADR-0154).

## Alternative considerate

- Campi degli effetti dentro `Hitscan`: `Hitscan` è simulazione (portata, azione, occhio) e i
  suoi campi cambiano gli spari; gli effetti sono presentazione e un gioco può darli a chi spara
  senza toccare l'arma.
- `ShotEffects` in `ferro_app::gameplay` accanto a `Hitscan`: i limiti di un componente si
  controllano nel caricatore di `ferro_scene` (`component_issues`), che non conosce i tipi di
  `ferro_app`; un valore sbagliato si vedrebbe solo a runtime e senza la riga del file.
- Spari letti dall'estrazione: gli eventi di un tick si cancellano all'inizio del tick dopo, quindi
  con più tick per frame o con le catture ai tick T (`ferro render`, gli screenshot degli scenari)
  gli spari dei tick non disegnati andrebbero persi; uno stato riempito a ogni tick vale ovunque.
- Sistema in `Extract`: gira solo quando si disegna (ADR-0013) e non può inviare la richiesta del
  suono.
- Sistema in `Gameplay` subito dopo `gameplay_fire_hitscan`: non vedrebbe gli `Shot` inviati dai
  sistemi del gioco nella stessa fase.
- Suono richiesto dal gioco: ogni gioco ripeterebbe la stessa regola; con il componente basta un
  campo, e un gioco che vuole altro non lo scrive.
- Suono come voce diretta sul motore audio, fuori dalla simulazione: niente riga `PlaySound` e un
  suono fuori dall'ordine delle richieste del tick (ADR-0063).
- Ritardo degli impatti ricavato dal file del tracciante: il sistema non legge file (gira in ogni
  tick, anche in `ferro sim`) e un'arma senza tracciante non avrebbe una velocità; il campo lo dice
  e il test dei contenuti del gioco lo confronta con il file.
- Bocca da un'entità figlia (`player/weapon/muzzle`): il figlio è alla posa di fine tick, non a
  quella mostrata al clic, da cui parte lo sparo; l'occhio dello sparo più uno spostamento negli
  assi della visuale è esatto e non cerca entità.
- Fiammata che segue l'arma (istanza riposizionata a ogni frame): servirebbe la visuale mostrata
  del tiratore nell'estrazione, e il fumo della fiammata ruoterebbe con la visuale; la fiammata dura
  30–50 ms.
- Seed dal tick e dall'indice dello sparo nel tick: uguale anche dopo un ripristino, ma il
  "numero dello sparo" di ADR-0150 e ADR-0152 è un contatore e basta a rendere ripetibili due
  esecuzioni.
- Hook di ripristino che svuota lo stato: un'API in più per lo stesso effetto; il tempo che torna
  indietro si vede già dal tick.
- Record di tutti gli spari della sessione: crescerebbero senza fine; 64 coprono più di sei secondi
  a dieci colpi al secondo, oltre la vita di ogni effetto di sparo (meno di 1,5 s per quelli di
  riferimento).

## Conseguenze

- `gameplay::SYSTEMS` ha quattro sistemi e l'ordine di `PostUpdate` di ogni app di gioco diventa
  `propagate_transforms`, `gameplay_shot_effects`, i sistemi del gioco, quelli dell'audio (precisa
  ADR-0120, ADR-0121 e ADR-0140).
- Le scene senza `ShotEffects` hanno gli stessi hash: il sistema scrive solo la risorsa non
  registrata. Con un suono di sparo cambiano gli hash delle sessioni che sparano (le richieste nel
  log): quando il trainer darà `ShotEffects` al giocatore, gli hash del percorso e di
  `course_session.hashes.jsonl` andranno rimisurati (docs/milestones/M6.md).
- Test: record, istanze, tempi, seed e fori di spari scritti a mano e di uno sparo da input
  scritto, identici in due esecuzioni; snapshot e hash uguali con lo stato svuotato o no; tempo che
  torna indietro; righe `PlaySound` e `SoundPlayed` in `events.jsonl` nel tick dello sparo; il
  frame estratto con le istanze attese e i fori.
