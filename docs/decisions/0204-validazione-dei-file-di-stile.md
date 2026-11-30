# ADR-0204: File di stile in `ferro validate` e `ferro schema`

- Stato: Accettata
- Data: 2026-11-29
- Milestone: test visivi (onda 5; precisa ADR-0099 e ADR-0105)

## Contesto

ADR-0105 chiede che `ferro validate` e `ferro schema` trattino i file di stile con `Style::parse` e
lo schema di `Style`; ADR-0099, scritto prima di M4, li riporta ancora come "not validated" (un
avviso), e così fa oggi `ferro validate` sul `style/default.ron` del trainer, che è uno stile
completo di M4. Restano da decidere quali file sono stili e se il controllo segue anche la LUT che
lo stile nomina, che l'estrazione legge e carica (ADR-0113): un percorso sbagliato oggi si scopre
solo rendendo.

## Decisione

- **Formato `style`**: ogni file RON sotto `style/` della cartella dei contenuti (la cartella del
  design, §2 e §10), riconosciuto dalla cartella come `sounds/`, `ui/` e `scenarios/`. Schema:
  `schemars::schema_for!(ferro_render::Style)` (`ferro schema style`).
- **Controllo**: `Style::parse` (sintassi, campi sconosciuti, tipi e intervalli con file, riga,
  colonna e campo, ADR-0105); poi, se c'è `lut`, il file deve esistere nella cartella dei contenuti
  con le regole di `ContentRoot` (lettere maiuscole comprese, con il "did you mean"): l'errore sta
  nel file di stile, alla riga del campo `lut`. Infine la LUT si legge con `Lut3d::parse_cube`, come
  la legge l'estrazione: i suoi errori puntano nel file `.cube` (riga e motivo).
- Il messaggio dei file non validati elenca anche `style/`.

## Alternative considerate

- Riconoscere uno stile dal nome della struct (`Style(...)`) ovunque: un file di stile fuori da
  `style/` non è previsto dal design e il riconoscimento per cartella è quello degli altri formati
  dei sottosistemi.
- Controllare anche gli stili nominati dalle scene fuori da `style/`: il controllo delle scene
  (ferro_scene) verifica già che il file esista; il formato resta legato alla sua cartella.
- Solo `Style::parse`, senza la LUT: un `lut` sbagliato passerebbe la validazione e farebbe
  fallire ogni cattura della scena.

## Conseguenze

- `Format::Style` in `crates/ferro_cli/src/formats.rs`; i test di `ferro validate` contano il file
  di stile del trainer fra i validati (nessun avviso sui contenuti del trainer) e controllano gli
  errori di uno stile sbagliato e della sua LUT; `ferro schema` elenca `style`.
- ADR-0099 e ADR-0105 ricevono la riga "Precisata da: ADR-0204".
