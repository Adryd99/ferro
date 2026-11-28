# ADR-0026: Presentazione su una superficie creata dal chiamante

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M3
- Precisata da: [ADR-0027](0027-overlay-del-frame.md) (overlay del chiamante, l'HUD, prima
  del present: `render_to_surface_with`)

## Contesto

Il renderer è headless (ADR-0020, ADR-0023): la finestra arriva da `ferro_app` (winit) e
`ferro_render` non deve dipendere da winit, che nella variante headless non si compila
(ADR-0001). Serve comunque presentare i frame su una finestra (`ferro run`, M3) e verificarlo
senza aspettare `ferro_app`.

## Decisione

- Il chiamante crea l'istanza con `Gpu::create_instance`, la superficie dalla sua finestra e il
  device con `Gpu::with_instance(instance, &request, Some(&surface))`, che considera solo gli
  adapter capaci di presentare su quella superficie.
- `WindowSurface::new(&gpu, surface, width, height, vsync)` configura la superficie:
  - formato: il primo formato sRGB offerto; altrimenti il primo formato con una vista sRGB
    (`view_formats`); altrimenti errore `SurfaceUnsupported`;
  - present mode `AutoVsync` o `AutoNoVsync`, latenza massima 2 frame (da tarare in M9 con
    l'utente), alpha `Auto`.
- `WindowSurface::resize` riconfigura; una dimensione nulla (finestra minimizzata) si ignora.
- `Renderer::render_to_surface(&surface, &scene, &settings)` disegna le stesse passate della
  cattura e presenta; `render_to_surface_with(..., overlay)` fa disegnare al chiamante (l'HUD)
  sopra il frame finito, prima del present (ADR-0027). Gestione di `CurrentSurfaceTexture`
  (wgpu 30):
  - `Success`: disegna e presenta; `Suboptimal`: disegna, presenta e riconfigura;
  - `Timeout`, `Occluded`: frame saltato, risultato `Ok(None)`;
  - `Outdated`: riconfigura e riprova una volta, poi frame saltato;
  - `Lost`: errore `SurfaceLost`: il chiamante distrugge il `WindowSurface` e solo dopo ne
    crea uno nuovo dalla stessa finestra (Vulkan e DXGI rifiutano una seconda swapchain su una
    finestra che ne ha ancora una);
  - `Validation`: errore GPU.
- I frame su finestra non leggono i timestamp: rileggerli bloccherebbe ogni frame. Le metriche
  restituite hanno i contatori e `gpu_ms: null`; i tempi GPU si misurano con le catture.
- winit è solo una **dev-dependency** per l'esempio `window` (API `ApplicationHandler` di winit
  0.30), con `required-features = ["window"]`. `ferro_render` dichiara la feature additiva
  `window` (attiva di default, ADR-0001), che abilita soltanto l'esempio: la variante headless
  (`--no-default-features`) non lo compila. Cargo non ha dev-dependency opzionali, quindi winit
  si compila nei test di entrambe le varianti; non richiede librerie di sistema in
  compilazione (X11 e Wayland si caricano con dlopen), quindi il job headless della CI non
  cambia.

## Alternative considerate

- winit come dipendenza normale opzionale: entrerebbe nel grafo della libreria per ogni crate
  che dipende da `ferro_render` con le feature di default.
- Nessun esempio con finestra: il percorso di presentazione resterebbe non verificato fino a
  `ferro_app`.
- Tempi GPU letti con un frame di ritardo: utile per l'overlay delle prestazioni di M9, si
  aggiunge allora senza cambiare l'API.

## Conseguenze

- `ferro_app` usa `WindowSurface` e `render_to_surface_with` (con l'HUD) nel runner con
  finestra; dopo `SurfaceLost` prima rilascia il vecchio `WindowSurface` (per esempio
  tenendolo in un `Option` e svuotandolo), poi costruisce il nuovo, come fa l'esempio `window`.
- L'esempio `window` si esegue a mano (apre una finestra, disegna N frame ed esce); i test
  automatici coprono la scelta del formato senza finestra.
