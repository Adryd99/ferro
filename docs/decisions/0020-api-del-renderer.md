# ADR-0020: API del renderer — scena come dati, risorse per handle

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M3
- Precisata da: [ADR-0027](0027-overlay-del-frame.md) (overlay del chiamante, l'HUD, prima
  del readback: `capture_with`)
- Precisata da: [ADR-0101](0101-modelli-materiale-evidenziazione-culling.md) (modelli e campi
  nuovi di `MaterialDesc`, evidenziazione per istanza)
- Precisata da: [ADR-0153](0153-decals-proiettati-nei-cluster.md) (decals e anello dei fori nella
  `RenderScene`, `MaterialDesc::receive_decals`)

## Contesto

Il design (§6) descrive le passate del renderer ma non la sua interfaccia. `ferro_render` sta
nello strato 4 (ADR-0005): non conosce l'ECS né la finestra, che arrivano da `ferro_app`. La
fase `Extract` del tick (design §4) copia i dati visivi per il renderer, quindi serve un input
che un'estrazione sottile possa riempire a ogni frame, e un modo per caricare mesh, texture e
materiali una volta sola.

## Decisione

- **Scena come dati semplici**, ricostruita a ogni frame dall'estrazione:
  `RenderScene { camera, sun, ambient, instances }`, con `Camera { transform, fov_y_degrees,
  near, far }` (la camera guarda lungo -Z della sua `ferro_core::Transform`, la scala è
  ignorata) e `RenderInstance { mesh, material, transform: Mat4 }`. Tutte le struct sono
  serializzabili con serde; il renderer non mantiene un grafo di scena proprio.
- **Risorse per handle**: `Renderer::add_mesh(label, &MeshData) -> MeshHandle`,
  `add_texture(label, &TextureData) -> TextureHandle`,
  `add_material(label, &MaterialDesc) -> MaterialHandle`, `update_material(handle, &desc)` per
  il ricaricamento a caldo. Gli handle sono indici opachi assegnati dal renderer, si
  serializzano come interi; un handle sconosciuto è un errore (`RenderError`), mai un panic.
  La rimozione delle risorse non c'è in v1: il trainer carica il livello una volta e il hot
  reload riscrive i materiali sul posto. `label` (di norma il percorso dell'asset) compare in
  tutti gli errori e nelle etichette GPU.
- **`MaterialDesc`** è la forma di runtime del materiale del design §5: stessi campi
  (`model`, `albedo`, `albedo_tint`, `normal`, `normal_strength`, `orm`, `roughness_scale`,
  `metallic_scale`, `uv_scale`, `emissive`, `style`), con handle al posto dei percorsi. Il file
  RON con i percorsi resta nello strato dei contenuti, che risolve i percorsi in handle.
- **Instancing automatico** (design §6): le istanze si ordinano in modo stabile per
  (pipeline, materiale, mesh) e le istanze consecutive con la stessa chiave diventano una sola
  draw call. L'ordine dipende solo dall'input, quindi due render della stessa scena sono
  identici.
- **Cattura**: `Renderer::capture(&scene, &settings, width, height) -> Capture` restituisce
  l'immagine RGBA8 (byte sRGB, righe dall'alto) e le informazioni del frame;
  `Capture::write(png)` scrive il PNG e accanto il JSON con camera, tick, impostazioni,
  adapter e metriche (design §6). `capture_with(..., overlay)` fa disegnare al chiamante
  (l'HUD) sopra l'immagine finita, prima del readback (ADR-0027).
- **Errori** con `thiserror`: ogni variante porta l'etichetta della risorsa o il campo, il
  valore atteso e quello trovato (principio 6).

## Alternative considerate

- Grafo di scena mantenuto dal renderer e sincronizzato con l'ECS: doppio stato e logica di
  sincronizzazione, senza vantaggi per scene della taglia del trainer.
- Handle generazionali: servono solo con la rimozione, che in v1 non c'è; si aggiungono
  quando serve senza cambiare l'API (gli handle sono opachi).
- Materiali con percorsi dentro il renderer: il renderer dovrebbe caricare asset e conoscere
  la cartella `content/`, contro gli strati di ADR-0005.

## Conseguenze

- `ferro_app` scrive l'estrazione: `Transform::matrix()` dell'entità diventa
  `RenderInstance::transform`, i percorsi dei materiali diventano handle al caricamento.
- `ferro_testkit` e la CLI (`ferro shot`) usano `capture`, o `capture_with` per l'HUD; le
  metriche (draw call, triangoli, tempi GPU per passata) finiscono nel JSON accanto al PNG.
- Le passate di M4 (luce, ombre, post) si aggiungono senza cambiare questa API: crescono
  `RenderSettings` e il contenuto di `RenderScene`. La passata UI/HUD (design §6, passata 9) è
  del chiamante, tramite l'overlay (ADR-0027).
