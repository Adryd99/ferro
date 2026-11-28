# ADR-0005: Strati delle crate e test di architettura

- Stato: Accettata
- Data: 2026-11-28
- Milestone: M0

## Contesto

Il design (§3) vuole crate piccole a strati, in cui ogni crate dipende solo da quelle sotto di
lei, e collegamenti solo tramite componenti ed eventi. Il diagramma «architettura a strati · 13
crate» ([../img/architettura.png](../img/architettura.png)) mostra sei livelli: Fondamenta
(`ferro_core`), ECS (`ferro_ecs`), Contenuti (`ferro_scene`), Sottosistemi (`ferro_render`,
`ferro_physics`, `ferro_assets`, `ferro_input`, `ferro_audio`, `ferro_ui`), Orchestrazione
(`ferro_app`, `ferro_testkit`), Giochi e CLI (`games/*`, `ferro_cli`). Preso alla lettera,
crate dello stesso livello non possono usarsi a vicenda. La regola va resa verificabile.

## Decisione

Strati effettivi (una crate può dipendere solo da crate di uno strato **strettamente
inferiore**):

| Strato | Crate | Livello del diagramma |
|--------|-------|-----------------------|
| 0 | `ferro_core`, `ferro_macros` (derive dei componenti) | Fondamenta |
| 1 | `ferro_ecs` | ECS |
| 2 | `ferro_scene` | Contenuti |
| 3 | `ferro_assets`, `ferro_physics`, `ferro_input`, `ferro_audio` | Sottosistemi |
| 4 | `ferro_render`, `ferro_ui` | Sottosistemi |
| 5 | `ferro_app` | Orchestrazione |
| 6 | `ferro_testkit` | Orchestrazione |
| 7 | `games/*` | Giochi e CLI |
| 8 | `ferro_cli` | Giochi e CLI |

Tre scostamenti dal diagramma, tutti per evitare duplicazioni o crate inutili:

1. **Render e UI sopra gli asset**: il renderer carica sulla GPU `MeshData` e `TextureData`
   di `ferro_assets` (e la UI le immagini dell'HUD); senza questa dipendenza i tipi andrebbero
   duplicati o spostati in `ferro_core`. Render e UI restano fratelli: la UI disegna con wgpu
   su una texture ricevuta dal chiamante e non conosce `ferro_render`.
2. **Test kit sopra l'app**: l'esecuzione degli scenari richiede il game loop; tenerla nel test
   kit permette ai giochi di eseguire i propri scenari in `cargo test` e alla CLI di riusare lo
   stesso codice in `ferro scenario`.
3. **CLI sopra i giochi**: il binario `ferro` collega i giochi di `games/*`, così `ferro sim`,
   `ferro run` e `ferro validate` conoscono i componenti del gioco senza che l'engine contenga
   logica di gioco. I giochi non conoscono la CLI.

Altre regole:

- Crate dello stesso strato non si conoscono (per esempio `ferro_physics` non sa che esistono
  audio, input o asset). I dati condivisi (trasformazioni, percorsi degli asset, righe di debug,
  diagnostica) vivono in `ferro_core`; i sistemi che collegano due sottosistemi stanno in
  `ferro_app` o nel gioco.
- `ferro_testkit` può essere dev-dependency di qualsiasi crate (golden, scenari).
- Il test `crates/ferro_cli/tests/layering.rs` legge `cargo metadata` e fallisce se una
  dipendenza viola gli strati o se una crate non ha strato. Una crate nuova si aggiunge alla
  tabella del test e a questo ADR.

## Alternative considerate

- Diagramma alla lettera: `MeshData`/`TextureData` duplicati tra asset e render, esecuzione
  degli scenari solo nella CLI (i giochi non potrebbero testarsi da soli), un binario per gioco.
- Solo una regola scritta: con più agenti in parallelo una dipendenza sbagliata passerebbe
  inosservata.

## Conseguenze

- `cargo test --workspace` blocca le violazioni in locale e in CI.
