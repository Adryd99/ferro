# ADR-0105: File di stile — formato `Style(...)` e conversione in `RenderSettings`

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M4
- Precisata da: [ADR-0106](0106-scena-di-riferimento-e-golden.md) (`default.ron` è il look delle
  golden della scena di riferimento; i suoi valori sono stati provati e confermati lì)
- Precisata da: [ADR-0204](0204-validazione-dei-file-di-stile.md) (formato `style` di
  `ferro validate` per i file di `style/`, con il controllo della LUT)

## Contesto

Il design (§2) vuole un file `style/default.ron` che raccoglie i parametri globali del look
(esposizione, LUT, intensità del bloom, colore delle ombre), così il look si cambia senza toccare
codice; il §5 chiede uno JSON Schema per ogni formato ed errori con file e riga. La scena nomina
il suo file di stile (`style: "style/default.ron"`); il formato del file appartiene al renderer,
che però non conosce la cartella `content/` (ADR-0005, ADR-0020) e non può leggere da solo la
LUT che lo stile nomina.

## Decisione

- `ferro_render::Style` è il formato: struct serde con `deny_unknown_fields`, tutti i campi con
  un default, JSON Schema derivato. Contiene solo il look:

  ```ron
  Style(
      exposure_ev: 0.0,
      tonemapper: agx,
      indirect_intensity: 1.0,
      shadows: (color: (0.0, 0.0, 0.0), intensity: 1.0, softness: 1.0),
      ssao: (radius: 0.5, intensity: 1.0),
      bloom: (intensity: 0.2, threshold: 1.0, knee: 0.5),
      lut: None, // oppure "luts/warm.cube", relativo a content/
      lut_strength: 1.0,
      vignette: 0.2,
      sharpening: 0.0,
  )
  ```

  Qualità (numero e risoluzione delle cascade, distanza delle ombre) e debug view restano solo in
  `RenderSettings`, impostate dal gioco o dalla CLI.
- `Style::parse(text, file) -> Result<Style, Diagnostic>`: legge con `ferro_core::from_ron`
  (sintassi, campi sconosciuti, tipi sbagliati: riga, colonna e campo) e poi valida gli intervalli
  con gli stessi limiti di `RenderSettings::validate`. Anche un errore di validazione porta file,
  riga, colonna e campo: un piccolo scanner dei percorsi delle chiavi RON del testo trova la
  posizione di `bloom.intensity`.
- `Style::apply(&self, base: RenderSettings, lut: Option<LutHandle>) -> RenderSettings`: `base`
  (qualità e debug view) con i campi del look sostituiti. Il percorso `lut` lo risolve il
  chiamante (legge il `.cube` dalla radice dei contenuti, `Lut3d::parse_cube`,
  `Renderer::add_lut`, ADR-0104); `Style::default().apply(RenderSettings::default(), None)` è
  `RenderSettings::default()`.
- `crates/ferro_render/content/style/default.ron` è il look predefinito e coincide con
  `Style::default()` (un test li confronta): i giochi lo copiano nel loro `content/style/` e lo
  modificano.

## Alternative considerate

- Stile come `RenderSettings` parziale: il file conterrebbe debug view, handle e impostazioni di
  qualità, che non sono look e cambiano con la macchina.
- Righe solo per gli errori di sintassi: l'errore più frequente di chi tara il look è un valore
  fuori intervallo, che senza riga va cercato a mano.
- LUT caricata dal renderer: il renderer dovrebbe conoscere la radice dei contenuti, contro gli
  strati di ADR-0005.

## Conseguenze

- `ferro validate` e `ferro schema` (traccia M2 e onde successive) validano i file di stile con
  `Style::parse` e ne stampano lo schema con `schemars::schema_for!(Style)`.
- Il ricaricamento a caldo dello stile (design §5) è: rileggere il file, `Style::parse`, `apply`
  e usare le impostazioni dal frame successivo.
- Lo scanner delle posizioni è locale a `ferro_render`; quando `ferro_core` saprà dare la
  posizione dei valori RON potrà sostituirlo.
