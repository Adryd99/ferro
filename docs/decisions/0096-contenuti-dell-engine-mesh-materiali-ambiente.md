# ADR-0096: Contenuti dell'engine — MeshRenderer, primitive, materiali, ambiente e stile

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M2
- Precisata da: [ADR-0110](0110-camera-luci-ed-estrazione.md) (componenti `Camera`, `PointLight` e
  `SpotLight`; conversione dei materiali e dell'ambiente nell'estrazione)
- Precisata da: [ADR-0113](0113-m4-nell-estrazione-e-camera-del-giocatore.md) (`Environment` senza `ambient`, con `sky`,
  `hdri_intensity` e `hdri_rotation_degrees`; componente `Highlight`)
- Precisata da: [ADR-0153](0153-decals-proiettati-nei-cluster.md) (`MaterialDesc::receive_decals`, da
  rispecchiare nel `Material` dei contenuti)
- Precisata da: [ADR-0154](0154-emettitori-e-decals-nelle-scene.md) (componenti `ParticleEmitter` e `Decal`, `Material::receive_decals`)

## Contesto

Le scene del design (§5) usano un componente `MeshRenderer` (mesh e materiale), un file di
materiale `Material(...)`, un `environment` con sole, cielo HDRI e probe, e uno `style`. Il
renderer di M3 (branch dell'onda 1) ha già `MaterialDesc`/`StyleParams`, `Sun` e `Ambient`, ma
`ferro_scene` (strato 2) non può dipendere da lui (ADR-0005), e il blockout del trainer vuole forme
semplici senza modelli. Il formato dello stile appartiene al renderer (M4).

## Decisione

**`MeshRenderer`** (componente registrato): `mesh: Option<AssetPath>` (anche `file.glb#mesh0`),
`primitive: Option<Primitive>`, `material: AssetPath`; esattamente uno tra `mesh` e `primitive`
(il caricatore lo controlla dove il valore è scritto o sovrascritto; il renderer salterà quelli non
validi creati a runtime). La riga del prefab del design
`(mesh: "models/bot.glb#mesh0", material: "materials/bot_red.ron")` si legge così com'è.
**`Primitive`**: `Cube` (lato 1 m, centrato), `Plane` (1 × 1 m nel piano XZ, normale +Y, a y = 0),
`Sphere` (diametro 1 m, centrata); la dimensione la dà il `Transform`.

**Materiale** (`Material(...)` in `materials/*.ron`): i campi del design con nomi e default di
`MaterialDesc` del renderer: `model` (`StandardPbr` di default, `Unlit`, `Foliage`,
`Transparent`, `Emissive`), `albedo`, `normal`, `orm` (`Option<AssetPath>`), `albedo_tint`
(1, 1, 1), `normal_strength` 1, `roughness_scale` 1, `metallic_scale` 0, `emissive` (0, 0, 0),
`style: StyleParams(rim: 0, wrap: 0, specular_clamp: 1, saturation: 1)`, `uv_scale` (1, 1); in
più, come `MaterialDesc` di M4, `alpha_cutoff` 0,5 (il test alfa di `Foliage`) e `opacity` 1
(la trasparenza di `Transparent`), che il design non scrive. Gli stessi limiti di
`MaterialDesc::validate` (valori finiti e non negativi; `alpha_cutoff`, `opacity` e `wrap` fra 0
e 1; `uv_scale` non nullo) sono errori nella posizione del campo; le texture devono esistere. I
materiali sono dati visivi (ADR-0007): non sono componenti e non entrano nello snapshot;
`SceneData::materials` li passa al renderer.

**`Environment`** (risorsa registrata, quindi nello snapshot): `sky_hdri: Option<AssetPath>`,
`sun: Sun(direction, color, intensity)` (default quelli della scena del design:
(−0,4, −1, −0,3), (1, 0,96, 0,9), 6), `ambient: Ambient(color, intensity)` (default del renderer
M3: (0,6, 0,7, 0,85), 0,5; serve finché non c'è l'IBL di M4), `probes: Option<AssetPath>`. Una scena
senza `environment` riceve quella di default: la risorsa c'è sempre.

**`Style { file: AssetPath }`** (risorsa registrata) solo quando la scena ne nomina uno: per ora
si controlla soltanto che il file esista; il formato lo definisce il renderer in M4.

**Registrazione**: `ferro_scene::register(world)` registra `Transform`, `Attachment`,
`MeshRenderer`, `Environment` e `Style`; l'app di un gioco lo chiama prima della configurazione del
gioco (ADR-0097).

## Alternative considerate

- Mesh come enum (`File(..)` o primitiva) in un solo campo: la riga del design non si leggerebbe
  più com'è scritta.
- Controllo "uno solo fra mesh e primitive" in `Deserialize` (`try_from`): vale anche per JSON e
  `--set`, ma l'errore arriverebbe dopo la struct, senza la posizione del campo sbagliato.
- Materiali come componenti o risorse: sono dati visivi e cambierebbero l'hash a ogni ritocco.
- Importare i tipi del renderer: viola gli strati; li si duplica con gli stessi nomi e default e
  il renderer convertirà `Material` in `MaterialDesc` (percorsi → handle).

## Conseguenze

- Il renderer (M3/M4) legge `MeshRenderer` ed `Environment` dal mondo e `SceneData::materials`.
- Cambiare un default qui o nel renderer richiede di cambiarlo in entrambi (test sui valori).
- Il renderer di M4 (branch `w2/lighting`) sostituisce `Ambient` con la luce dell'ambiente (IBL)
  e il cielo procedurale `Sky`: all'integrazione `Environment.ambient` si toglie o diventa ciò
  che il renderer legge. `Environment` è nello snapshot, quindi cambiano gli hash delle scene da
  file (quello di `range_a` in M2.md): va fatto prima che qualcuno li fissi.
