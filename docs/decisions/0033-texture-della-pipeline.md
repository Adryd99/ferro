# ADR-0033: Texture della pipeline — dimensioni, BC7/BC5, ORM, delighting, stilizzazione

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M7 (fase 2: pipeline)

## Contesto

Il design (§2, §7) vuole texture ridimensionate al budget con densità di 512 px/m per
l'ambiente, mipmap, BC7 per il colore e BC5 per le normali in KTX2, canali ORM impacchettati,
un delighting approssimato dell'albedo e un passaggio `--stylize` per i materiali tileable
(meno dettaglio ad alta frequenza, valori compressi verso la palette, normal map attenuata).
Non fissa le formule, l'encoder BC, i canali né come si importano i materiali tileable.

## Decisione

**Dimensione** (una per materiale, quadrata, potenza di due, uguale per tutti i ruoli):
- profili d'ambiente (`prop`, `prop_large`, `architecture`): `S = 512 · √(area / area UV)`
  (area della superficie in m², area UV in unità di texture), arrotondata alla potenza di due
  più vicina in scala logaritmica;
- `hero_weapon` e `character`: il massimo del budget;
- poi limitata tra 64 (`min_texture_size`) e il massimo del budget, che vince se è il minore
  (la configurazione rifiuta comunque un `texture_size` di profilo sotto `min_texture_size`,
  che darebbe texture fuori budget), e, per ultimo, mai oltre la potenza di due più vicina al
  lato maggiore della texture sorgente (niente ingrandimenti, nemmeno sotto i 64). Il report
  riporta la densità ottenuta in px/m.
- materiali tileable: la dimensione del sorgente (potenza di due più vicina), al massimo 2048.

**Ruoli e formati** (tutti con catena di mip completa fino a 1×1):

| Ruolo | Contenuto | Formato |
|---|---|---|
| `albedo` | base color (alpha solo se il materiale non è opaco) | BC7 sRGB |
| `normal` | X e Y in spazio tangente, convenzione OpenGL (+Y in alto) | BC5 (Z si ricostruisce nello shader) |
| `orm` | R occlusion (AO bakeata, altrimenti l'occlusion del sorgente), G roughness, B metallic | BC7 lineare |
| `emissive` | colore emesso | BC7 sRGB |

Senza texture di roughness/metallic nel sorgente i canali G e B valgono 1 (i fattori del
materiale restano moltiplicatori, come in glTF); senza AO, R vale 1. Un ruolo senza dati
(nessuna texture e niente bake) non produce file. Il manifest registra materiale e ruolo di
ogni texture (`textures`, ADR-0032).

**Scale della normal map e strength dell'occlusion.** Sono i due fattori che non restano
moltiplicatori: il GLB processato non ha riferimenti a texture che li portino, quindi
finiscono nei texel e nel GLB valgono 1. Il bake li include già (l'importer glTF di Blender
applica lo scale come forza del nodo Normal Map della mesh alta); quando si riusano le mappe
del sorgente (strumenti integrati, materiale senza bake) si applicano con le formule glTF,
`normalize((2c − 1) · (s, s, 1))` per le normali e `1 + strength · (ao − 1)` per
l'occlusion, prima del delighting (che divide per l'occlusion effettiva) e dell'ORM.

**Mip.** Colore e dati filtrati in luce lineare come in ADR-0030; le normal map si
decodificano in vettori, si mediano e si **rinormalizzano** a ogni livello. I livelli sotto i
4×4 si comprimono replicando i bordi fino a un blocco intero.

**Compressione.** Crate `block_compression` 0.11 (Rust puro, porting dei kernel ISPC di Intel
eseguito sulla CPU): BC7 con i preset `opaque_basic` (alpha tutto 255) o `alpha_basic`, BC5
dall'encoder della stessa crate. L'immagine si divide in fasce di righe di blocchi compresse
in parallelo: ogni blocco è indipendente, quindi il numero di thread non cambia i byte.
`intel_tex_2` è scartata: i suoi kernel ISPC cambiano risultato con il set di istruzioni della
CPU.

**Delighting** (solo modelli, euristica approssimata: va controllata a vista con la debug view
albedo):
1. divisione per l'AO attenuata: `a / max(lerp(1, ao, k_ao), 0.25)`, `k_ao = 0.7`;
2. appiattimento della luminanza a bassa frequenza: luminanza sfocata (box blur ripetuto,
   raggio 1/8 del lato, solo sui texel coperti dalle UV), guadagno
   `(media / sfocata)^k_flat` limitato a [0,5; 2], `k_flat = 0.5`;
3. spinta verso la palette (se `ImportConfig.palette` non è vuota): ogni colore si avvicina
   del 15% al colore della palette più vicino in Oklab.

**Stilizzazione** (`--stylize`, pensata per i materiali tileable, ammessa anche sui modelli):
1. dettaglio ad alta frequenza ridotto: `lerp(a, blur(a), 0.5)` con raggio 1/128 del lato
   (bordi a ripetizione per i tileable, a clamp per gli atlanti dei modelli);
2. valori compressi: contrasto della luminanza ridotto all'85% attorno alla media, poi spinta
   del 30% verso la palette;
3. normal map attenuata: `normalize(lerp(+Z, n, 0.6))`, cioè X e Y × 0,6 verso la normale
   piatta, che funziona anche per normali con Z nulla.

Tutti i coefficienti stanno in `ImportConfig` (`delight`, `stylize`, `palette`) con questi
default; la palette è una lista di colori sRGB `"#rrggbb"`.

**Materiali tileable** (`import_material`): mappe separate di ambientCG o Poly Haven trovate
per suffisso accanto all'albedo (`_Color`/`_diff`/`_albedo`, `_NormalGL`/`_nor_gl`,
`_NormalDX`/`_nor_dx` con G invertito, `_Roughness`/`_rough`, `_Metalness`/`_metal`,
`_AmbientOcclusion`/`_ao`, `_arm` già impacchettata come ORM). Il sorgente del manifest è
l'albedo, le altre mappe vanno in `inputs`. Output `processed/materials/<nome>_<ruolo>.ktx2`,
dimensione massima 2048, nessun delighting (le mappe sono già albedo).

## Alternative considerate

- Dimensione fissa per profilo: spreca memoria sui prop piccoli e perde nitidezza sui grandi;
  la densità costante è quella che il design chiede.
- BC1/BC3 per il colore: qualità peggiore a parità di memoria per BC1 con alpha; BC7 è il
  formato del design.
- Normal map in BC7 a tre canali: costa uguale e comprime peggio X e Y di BC5.
- Delighting con stima della luce da più viste o reti neurali: fuori portata in v1.
- Fattori del materiale cotti nelle texture: si perde la possibilità di regolarli nel RON.

## Conseguenze

- Lo shader standard legge l'albedo sRGB, ricostruisce la Z della normale da BC5 e legge
  l'ORM con R=occlusion, G=roughness, B=metallic, moltiplicati per i fattori del materiale.
- La compressione BC7 di una texture 2048 con le mip richiede alcuni secondi su più thread:
  i test usano immagini piccole.
