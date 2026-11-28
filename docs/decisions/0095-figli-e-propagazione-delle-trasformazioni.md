# ADR-0095: Figli, aggancio e propagazione delle trasformazioni

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M2

## Contesto

I figli di scene e prefab sono entità separate (`bot_1/weapon`, ADR-0094) che devono seguire il
genitore: l'arma segue il bot, la testa (bersaglio dello scenario `look_at: "bot_1/head"`) segue il
corpo. Il design (§4) mette la copia delle trasformazioni dalla fisica nella fase `Physics` e i
danni in `PostUpdate`, ma non dice come si esprime il legame né in quale spazio vive `Transform`.
Fisica, renderer, audio e test kit leggono già `Transform` come posizione nel mondo.

## Decisione

- Componente registrato **`Attachment { parent: Entity, local: Transform }`** (`ferro_scene`): il
  figlio con la sua trasformazione nello spazio del genitore. È stato simulato (snapshot e hash):
  l'handle del genitore si ripristina identico (ADR-0092).
- **`Transform` è sempre in spazio mondo**, per ogni entità: nessuno deve sapere se un'entità ha
  un genitore per leggerne la posizione.
- Il sistema **`propagate_transforms`** gira come **primo sistema di `PostUpdate`** (l'engine
  registra i propri contenuti prima della configurazione del gioco, ADR-0097): dopo `Physics`,
  che muove le radici, e prima dei sistemi di danni e morti, dell'applicazione dei comandi e
  dell'estrazione per il renderer. Per ogni entità agganciata calcola
  `mondo = mondo_del_genitore.mul_transform(locale)` (scala per scala, senza shear: è la regola
  di `Transform::mul_transform`) e lo scrive nel suo `Transform` (lo crea se manca).
- I genitori si risolvono prima dei figli **qualunque sia l'ordine delle entità**: per ogni
  entità si risale la catena fino a una radice o a un antenato già calcolato, poi si scende.
  Una radice senza `Transform` vale l'identità.
- **Genitore morto** (despawn): il figlio resta dov'era e non viene distrutto in automatico; chi
  distrugge un genitore distrugge anche i figli se serve. **Ciclo** (possibile solo modificando
  gli `Attachment` a runtime): le entità del ciclo restano dove sono.
- Il caricatore scrive già le trasformazioni del mondo iniziali (stessa formula), quindi lo stato
  subito dopo il caricamento è coerente e la prima propagazione non cambia nulla.
- Per muovere un figlio rispetto al genitore si cambia `Attachment.local`: una scrittura diretta
  nel `Transform` di un figlio viene sovrascritta alla propagazione successiva.

## Alternative considerate

- `Transform` locale più un `GlobalTransform` (come Bevy): due componenti per entità e ogni
  sistema deve sapere quale leggere; i nostri sistemi lavorano tutti nel mondo.
- Propagazione in `PreUpdate`: i figli resterebbero indietro di un tick dopo `Physics` per i danni
  e per il renderer.
- Propagazione solo nell'estrazione: il gameplay (testa come bersaglio) vedrebbe posizioni
  sbagliate.
- Ordine dei genitori dedotto dagli indici delle entità: vale per le scene appena caricate, non per
  entità create dopo nello slot di una distrutta.
- Despawn automatico dei figli: comportamento nascosto nell'ECS, che non conosce gerarchie
  (ADR-0090); si aggiunge quando un sistema del trainer ne avrà bisogno.

## Conseguenze

- I sistemi di `Gameplay` vedono i figli dove erano alla fine del tick precedente se il genitore si
  è mosso nello stesso tick; da `PostUpdate` in poi sono aggiornati.
- Gli handle dentro `Attachment` compaiono nello snapshot (`"parent": "1v0"`) e in `ferro diff`.
