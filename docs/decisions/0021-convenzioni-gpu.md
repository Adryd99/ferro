# ADR-0021: Convenzioni GPU del renderer

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M3
- Precisata da: [ADR-0029](0029-ombre-del-sole.md) (shadow map reverse-Z)

## Contesto

Il design (§6) fissa Forward+, MSAA e HDR ma non le convenzioni di basso livello che ogni
passata deve condividere: profondità, spazi colore, tangenti, layout delle struct GPU. Una
scelta diversa in una passata (ombre, SSAO, decals, particelle) romperebbe le altre.

## Decisione

- **Coordinate**: metri, +Y in alto, destrorso, la camera guarda lungo -Z (come
  `ferro_core::Transform`); facce frontali in senso antiorario; origine delle UV in alto a
  sinistra (glTF), quindi nessuna inversione delle V nel campionamento.
- **Profondità reverse-Z**: `Depth32Float`, vicino → 1 e lontano → 0, confronto `Greater`,
  clear a 0. La proiezione è `perspective_rh` con `near` e `far` scambiati. Dà precisione
  uniforme anche sulle linee di tiro lunghe di un FPS.
- **Colore**: gli shader lavorano in lineare. Le texture di colore (albedo) devono essere
  sRGB (`Rgba8UnormSrgb`, `Bc7RgbaUnormSrgb`), quelle di dati (normal map, ORM) lineari; un
  formato sbagliato è un errore del materiale. L'uscita della cattura è `Rgba8UnormSrgb`: i
  byte del PNG sono sRGB. In M4 la scena passa da un target HDR `Rgba16Float` con MSAA 4x e
  tonemapping prima dell'uscita.
- **Debug view**: scrivono il valore grezzo nell'uscita a 8 bit (una normale `n` diventa i
  byte `(n * 0.5 + 0.5) * 255`; roughness e metallic in scala di grigi lineare), così test e
  agente leggono i valori direttamente dal PNG. Lo sfondo delle debug view è nero.
- **Tangenti**: `xyz` più segno in `w`; la bitangente `cross(n, t) * w` punta verso le V
  decrescenti (l'alto dell'immagine), la convenzione delle tangenti glTF esportate da Blender
  (MikkTSpace) e delle normal map "verde in alto". Se la mesh non ha tangenti si generano per
  triangolo (metodo di Lengyel) con ortogonalizzazione di Gram-Schmidt; con UV degeneri si usa
  un vettore perpendicolare qualsiasi. Delle normal map si usano solo X e Y e Z si ricostruisce
  (funziona anche con BC5).
- **Istanze specchiate** (determinante negativo): pipeline con facce frontali in senso orario
  e segno della bitangente invertito, così il back-face culling resta corretto.
- **Struct GPU**: `#[repr(C)]` con array `[f32; N]` e `bytemuck` (nel workspace i tipi glam
  sono allineati a 4 byte). Ogni struct uniform ha un test che la confronta con la struct WGSL
  (layout calcolato da naga): stessi campi nello stesso ordine, con nome e offset uguali
  (`offset_of!` in Rust), e stessa dimensione, così anche due campi `vec4` scambiati falliscono.
  Le costanti condivise (debug view, modelli di materiale) si verificano tra Rust e WGSL.

## Alternative considerate

- Profondità standard (vicino → 0): precisione concentrata vicino alla camera, z-fighting in
  lontananza.
- `Depth24Plus`: nessun vantaggio su `Depth32Float` con reverse-Z.
- Uscita lineare e conversione sRGB a mano nello shader: più codice e più occasioni di
  sbagliare la gamma.
- Tangenti MikkTSpace esatte: richiedono una dipendenza in più; la pipeline asset (M7)
  esporta già le tangenti da Blender, la generazione serve solo come ripiego.

## Conseguenze

- Tutte le passate future (ombre, SSAO, decals, particelle morbide) leggono la profondità
  come reverse-Z.
- I test GPU controllano i colori delle debug view con valori esatti.
- Un nuovo campo in una struct uniform richiede di aggiornare Rust e WGSL insieme, altrimenti
  il test di layout fallisce senza bisogno della GPU.
