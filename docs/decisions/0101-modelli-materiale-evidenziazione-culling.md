# ADR-0101: Modelli Foliage, Transparent ed Emissive, evidenziazione dei nemici, frustum culling e debug view

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M4
- Precisata da: [ADR-0102](0102-illuminazione-indiretta.md) e [ADR-0103](0103-ssao-gtao.md)
  (debug view `probes` e `ao`)
- Precisata da: [ADR-0151](0151-particelle-nel-frame.md) (trasparenti ordinate insieme agli
  emettitori di particelle)
- Precisata da: [ADR-0153](0153-decals-proiettati-nei-cluster.md) (`receive_decals` dei materiali:
  personaggi e nemici evidenziati senza decals)

## Contesto

Il design (§5) elenca cinque modelli di shader per la v1: `StandardPbr`, `Unlit`, `Foliage`
(alpha test, doppia faccia), `Transparent`, `Emissive`; M3 ha i primi due. Il §6 chiede una
modalità "highlight nemici" (contorno o tinta opzionale, attivabile dal gioco, nessun outline
cartoon di default), il frustum culling per entità e le debug view di ombre, cluster, overdraw e
wireframe. I nomi dei modelli e dei campi sono un contratto: il `Material` dei contenuti
(`ferro_scene`) li rispecchia (ADR-0020).

## Decisione

- **Campi nuovi di `MaterialDesc`** (default che non cambiano i materiali esistenti):
  `alpha_cutoff` (0–1, default 0,5; usato da `Foliage`) e `opacity` (0–1, default 1; usato da
  `Transparent`). L'alpha è il canale A della texture albedo (lineare anche nelle texture sRGB).
- **`Foliage`**: shading `StandardPbr`; scarta i frammenti con alpha `< alpha_cutoff`; nessun
  back-face culling, e sulle facce posteriori la normale si inverte. Proietta ombre con lo stesso
  alpha test ed entra nel depth prepass.
- **`Transparent`**: shading `StandardPbr` completo (sole con ombre, luci locali, ambiente);
  alpha `= albedo.a × opacity`; uscita premoltiplicata `(rgb·α, α)` con blending
  `One, OneMinusSrcAlpha`, test di profondità senza scrittura, back-face culling. Disegnato nella
  passata `transparent` dopo il cielo, ordinato dal più lontano al più vicino per distanza dalla
  camera del centro della sfera di ingombro (ordinamento stabile: a parità vale l'ordine della
  scena). Non proietta ombre e non entra nel prepass.
- **`Emissive`**: una superficie che emette `albedo × emissive` (texture per tinta, con la
  saturazione di stile, per il moltiplicatore HDR per canale `emissive`): un'insegna o una lampada
  che alimenta il bloom. Non riceve luce né ombre, proietta ombre. Negli altri modelli
  `emissive` resta una radianza sommata (ADR-0025). La vista `lighting` la mostra bianca come
  `Unlit`.
- **Evidenziazione** (`RenderInstance::highlight: Option<Highlight>`, default `None`):
  `Highlight { color, tint, outline_px }`. `tint` (0–1) mescola il colore finale dell'istanza
  verso `color` (radianza HDR) dopo lo shading; `outline_px` (0–16) disegna un contorno largo
  `outline_px` pixel con la tecnica dello scafo invertito: nella passata opaque, dopo i batch
  normali, le facce posteriori della mesh spostate lungo la normale proiettata sullo schermo, a
  colore pieno `color`, con test e scrittura di profondità (gli occlusori lo coprono: niente
  wallhack). Funziona sulle mesh a normali morbide (capsule dei bot); sugli spigoli vivi il
  contorno si apre. Solo nella vista finale. Le istanze `Transparent` prendono solo la tinta:
  lo scafo, disegnato nella passata opaque prima che il vetro sia nel depth buffer, riempirebbe
  tutta la sagoma del colore del contorno.
- **Frustum culling sulla CPU** per istanza: sfera di ingombro della mesh (centro del box delle
  posizioni, raggio fino al vertice più lontano), trasformata (centro per la matrice, raggio per
  l'allungamento massimo della parte 3×3 `M` della matrice, cioè il suo valore singolare massimo,
  maggiorato dalla radice del minore tra la massima somma per riga dei valori assoluti di `MᵀM`
  (Gershgorin) e la sua traccia) e confrontata con i sei piani di `view_proj` (reverse-Z). Con
  colonne ortogonali (traslazione × rotazione × scala) il raggio è esatto, la scala dell'asse più
  lungo; le matrici delle istanze possono contenere shear (una scala non uniforme del genitore per
  un figlio ruotato), che allunga alcune direzioni più della colonna più lunga, fino a √3 volte, e
  il raggio lo copre. Le istanze scartate non entrano in prepass, opaque, transparent e contorni e
  si contano in `culled_instances`. I caster delle ombre si scartano per cascade (ADR-0029), le
  luci contro il frustum (ADR-0100).
- **Debug view nuove** (nomi della CLI): `shadow_cascades` (ADR-0029), `light_clusters`
  (ADR-0100), `overdraw` (frammenti che superano il test di profondità nelle passate opaque e
  transparent, sommati e mostrati su una rampa: 1 blu, 2 verde, 3 giallo, 4 arancio, 5 o più
  rosso), `wireframe` (spigoli bianchi antialiasati su superfici grigie con le linee nascoste
  rimosse; mostra le facce che disegnano le altre passate, entrambe per i materiali a doppia
  faccia come `Foliage`, e i triangoli interi, anche dove l'alpha test taglia). Il wireframe
  usa sempre lo shader con coordinate baricentriche e lettura dei vertici
  da storage buffer (una sola strada su tutti gli adapter, niente `POLYGON_MODE_LINE`): i buffer
  delle mesh hanno anche l'uso `STORAGE`. `ao` e `probes` arrivano con SSAO e light probe nella
  seconda parte di M4.

## Alternative considerate

- Alpha-to-coverage per `Foliage`: bordi più morbidi con l'MSAA, ma il pattern dipende
  dall'implementazione; si può aggiungere dopo la validazione del look.
- Trasparenze ordinate per triangolo o OIT: costo e complessità senza un bisogno del trainer.
- `Emissive` come `StandardPbr` con una texture di emissione: un campo texture in più nel
  materiale; con albedo × emissive l'insegna usa la sua texture e resta un solo slot.
- Contorno in screen space da una maschera (stencil o ID): segue ogni forma, ma servono una
  passata e un target in più; lo scafo invertito costa un draw per istanza evidenziata.
- Wireframe con `PolygonMode::Line`: dipende da una feature opzionale e le linee sono di un
  pixel senza antialiasing.

## Conseguenze

- `MaterialModel` ha cinque varianti con i nomi del design; il test delle costanti condivise
  confronta i valori con lo shader.
- `InstanceRaw` porta l'evidenziazione (un `vec4` in più per istanza).
- I test GPU verificano il taglio dell'alpha test, l'ordine delle trasparenze, l'emissione HDR,
  tinta e contorno e lo scarto delle istanze fuori schermo nelle metriche.

## Revisione di M4 (2026-11-28)

Dopo la revisione del ramo `w2/lighting`: il raggio della sfera trasformata copre anche le
matrici con shear (prima la colonna più lunga, che le sottostimava e scartava istanze visibili e
le loro ombre); le istanze `Transparent` non hanno più il contorno (prima riempiva la sagoma); il
wireframe disegna entrambe le facce dei materiali a doppia faccia (prima spariva il retro del
fogliame). Test: matrice con shear accanto al piano lontano, piano e immagine di un vetro
evidenziato, wireframe del fogliame visto da dietro.
