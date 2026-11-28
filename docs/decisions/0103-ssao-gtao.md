# ADR-0103: SSAO — GTAO semplificato a mezza risoluzione con blur bilaterale

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M4

## Contesto

Il design (§6, passata 4) chiede un GTAO semplificato a mezza risoluzione con blur bilaterale.
ADR-0028 fissa la posizione della passata `ssao` (dopo `light_culling`) e i suoi ingressi, la
profondità e le normali del depth prepass a un campione; la texture che scrive la legge la
passata opaque. L'occlusione dello schermo deve scurire solo la luce ambiente e indiretta, mai il
sole: gli angoli in ombra del sole si scurirebbero due volte. Servono anche una debug view e un
modo di spegnerla.

## Decisione

- **Impostazioni** `RenderSettings::ssao` (`SsaoSettings`): `radius` (raggio d'effetto in metri,
  da 0,05 a 5, default 0,5) e `intensity` (esponente dell'occlusione, da 0 a 4, default 1; con 0
  la passata si limita a riempire la texture di 1).
- **Passata `ssao`**: tre render pass a schermo intero alla mezza risoluzione
  `ceil(w/2) × ceil(h/2)` in `Rg16Float` (r: occlusione, g: distanza di vista in metri), con una
  sola coppia di timestamp:
  1. `gtao`: per ogni pixel profondità e normale del prepass nel pixel pieno `(2x, 2y)`; posizione
     in view space dalla profondità reverse-Z; 2 fette (direzioni sullo schermo ruotate per pixel
     da un rumore a gradiente interleaved, funzione delle sole coordinate: deterministico) × 2
     lati × 6 passi entro il raggio proiettato (al massimo 64 pixel pieni); per lato l'orizzonte
     più alto, con l'attenuazione di XeGTAO verso l'orizzonte basso nell'ultimo 61,5% del raggio;
     integrale della visibilità coseno pesato dalla lunghezza della normale proiettata (Jimenez et
     al., 2016); occlusione = visibilità^intensity. Dove non c'è geometria vale 1.
  2. `blur_x` e `blur_y`: blur bilaterale separabile a 7 tap, pesi gaussiani per la somiglianza
     della distanza di vista (scarto relativo del 10%).
- **Applicazione**: nel fragment della passata opaque l'occlusione a piena risoluzione viene dai
  4 texel vicini della mezza risoluzione, pesati bilinearmente e per somiglianza della distanza;
  se nessun vicino è compatibile vale 1. Moltiplica l'occlusione del materiale (ORM.r) e con
  essa la sola luce indiretta (diffuso e speculare di IBL e probe, ADR-0102): mai il sole, le luci
  locali, il rim o l'emissione. Le superfici `Transparent` non sono nel prepass e non la usano.
- La passata calcola l'occlusione per le viste `final`, `lighting` e `ao`; nelle altre riempie la
  texture di 1.
- **Debug view** `ao`: l'occlusione che moltiplica la luce indiretta (ORM.r × SSAO), grigio
  lineare, sfondo nero.

## Alternative considerate

- SSAO classico a campioni nell'emisfero (Crytek, HBAO): più rumore e aloni a parità di costo.
- Piena risoluzione: quattro volte il costo; dopo il blur la differenza non si vede nello stile
  del trainer.
- Rumore temporale con accumulo (XeGTAO completo): richiede una storia dei frame o la TAA, che
  il design esclude (§2).
- AO anche sul sole: scurirebbe due volte gli angoli già in ombra, contro il design.

## Conseguenze

- Precisa ADR-0028 (la passata `ssao` entra nella lista) e ADR-0025 (l'occlusione dello schermo
  si somma a quella del materiale, sulla sola luce indiretta).
- Test GPU: nella vista `ao` l'angolo interno tra pavimento e muri è più scuro del pavimento
  aperto; con `intensity: 0` la vista è bianca; il sole non cambia con l'SSAO.
