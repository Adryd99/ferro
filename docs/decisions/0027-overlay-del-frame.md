# ADR-0027: Overlay del chiamante sul frame finito (passata HUD)

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M3 (serve a M8)

## Contesto

Il design (§6) chiude il frame con la passata 9, UI/HUD "sopra tutto, senza post". Per
ADR-0005 e ADR-0080 `ferro_ui` disegna con wgpu su una vista ricevuta dal chiamante,
nell'encoder del frame, dopo il post e prima del submit (`UiRenderer::render(device, queue,
encoder, view, ...)`), senza conoscere il renderer. `Renderer::capture` (ADR-0020) e
`Renderer::render_to_surface` (ADR-0026) invece registrano il frame, lo inviano e lo leggono o
lo presentano da soli: né `ferro run` né `ferro shot` potrebbero disegnare il mirino, contro la
promessa di ADR-0020 che le passate nuove non cambino l'API.

## Decisione

- Due varianti con un **overlay**, una closure chiamata una volta per frame subito dopo la
  passata `tonemap` e prima di tutto il resto (copia di readback e timestamp per le catture,
  submit e present per le finestre):
  - `Renderer::capture_with(&scene, &settings, width, height, overlay) -> Capture`;
  - `Renderer::render_to_surface_with(&surface, &scene, &settings, overlay)
    -> Option<FrameMetrics>`;
  - `overlay: impl FnOnce(FrameOutput<'_>)`; `capture` e `render_to_surface` sono le stesse
    chiamate con un overlay vuoto.
- `FrameOutput` contiene `device`, `queue`, `encoder` (`&mut`, con le passate del renderer già
  registrate), `view` (l'immagine tonemappata: si disegna sopra con `LoadOp::Load`), `format`
  (sempre sRGB: `Rgba8UnormSrgb` nelle catture, il formato della superficie nelle finestre) e
  `size` in pixel.
- Submit, readback e present restano del renderer, quindi l'overlay finisce allo stesso modo
  nell'immagine catturata e in quella presentata. Le scritture dell'overlay con
  `Queue::write_buffer` arrivano prima del frame, perché wgpu le applica al submit successivo.
- **Errori**: gli errori wgpu causati dalle passate dell'overlay tornano come
  `RenderError::Gpu` del frame; l'immagine è persa e il renderer resta utilizzabile. La closure
  non restituisce nulla: chi ha un disegno che può fallire (`UiError`) tiene il risultato in una
  variabile e decide dopo il ritorno (un avviso in finestra, un errore in `ferro shot`).
- Quando un frame su finestra è saltato (`Ok(None)`) l'overlay non viene chiamato.
- Le passate dell'overlay non entrano nelle metriche del frame: la UI riporta le proprie.

## Alternative considerate

- `encode_frame_into(&mut encoder, view, ...)` con submit e present lasciati al chiamante: più
  flessibile, ma ogni chiamante ripeterebbe readback, timestamp, present e la riconfigurazione
  delle superfici `Suboptimal`, e una cattura non sarebbe più una sola chiamata.
- Overlay che restituisce un `Result` con un errore generico: un tipo d'errore in più nell'API
  (o un `Box<dyn Error>` dentro `RenderError`) per un caso che il chiamante gestisce meglio con
  il proprio tipo.
- Un trait `Overlay` al posto della closure: stesso potere, più codice per ogni uso.
- Passata HUD dentro `ferro_render`: contro ADR-0005, render e UI non si conoscono.

## Conseguenze

- `ferro_app` disegna l'HUD con `render_to_surface_with` e chiama `UiRenderer::end_frame` dopo
  il ritorno (ADR-0080); `ferro shot` con l'HUD usa `capture_with`. Un `UiRenderer` è creato per
  un formato: il chiamante usa `FrameOutput::format` per scegliere quello giusto.
- Il test GPU `overlays_draw_on_top_of_the_finished_frame` verifica che l'overlay disegni sopra
  l'immagine tonemappata lasciando intatto il resto, che non cambi le metriche e che un overlay
  sbagliato dia un errore e non un panic. Il percorso su finestra chiama l'overlay con lo stesso
  codice; senza una finestra nei test automatici lo eserciterà `ferro_app`.
- Precisa ADR-0020 (cattura) e ADR-0026 (presentazione).
