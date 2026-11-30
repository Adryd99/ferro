//! The files of a new game (ADR-0161): its manifest, `src/lib.rs` with the `GAME` constant, a
//! smoke test, the content folders of design §10 with an empty scene, and its `CLAUDE.md`.

/// The placeholder the templates use for the game's name.
const PLACEHOLDER: &str = "__GAME__";

/// `src/lib.rs` (valid Rust as it is: the name only appears in strings and comments, so the
/// CLI's tests compile it).
const LIB_RS: &str = include_str!("template/lib.rs");

/// The content folders of design §10, in its order; `scenes/` gets the empty scene, the
/// others a `.gitkeep`.
pub const CONTENT_FOLDERS: [&str; 11] = [
    "raw",
    "processed",
    "scenes",
    "prefabs",
    "materials",
    "particles",
    "sounds",
    "style",
    "input",
    "scenarios",
    "golden",
];

/// The scene every new game starts with.
pub const EMPTY_SCENE: &str = "scenes/empty.ron";

const CARGO_TOML: &str = r#"[package]
name = "__GAME__"
description = "__GAME__: a game built on Ferro."
version.workspace = true
edition.workspace = true
rust-version.workspace = true
publish.workspace = true

[dependencies]
ferro_app.workspace = true
ferro_core.workspace = true

[lints]
workspace = true
"#;

const SMOKE_RS: &str = r#"//! Smoke test of the game created by `ferro new`: the empty scene loads and runs.

use ferro_app::{RunOptions, run_headless};
use ferro_core::AssetPath;

use __GAME__::GAME;

#[test]
fn the_empty_scene_loads_and_runs() {
    let scene = AssetPath::parse("scenes/empty.ron").expect("a content path");
    let mut built = GAME
        .scene_app(&GAME.content_root(), &scene, None)
        .expect("the empty scene loads");
    let options = RunOptions {
        ticks: 128,
        ..RunOptions::default()
    };
    let report = run_headless(&mut built.app, &options).expect("no output files");
    assert!(report.completed, "{:?}", report.failure());
}
"#;

const EMPTY_SCENE_RON: &str = r#"// scenes/empty.ron: the empty scene `ferro new` starts the game with. Add entities (with
// prefabs and materials), then check the content with `ferro validate`.
Scene(
    seed: 1,
    entities: [],
)
"#;

const CLAUDE_MD: &str = r#"# __GAME__ — istruzioni per l'agente

`__GAME__` è un gioco costruito su Ferro, creato con `ferro new __GAME__`. Le regole
dell'engine in [../../CLAUDE.md](../../CLAUDE.md) valgono anche qui (determinismo, lingua,
controlli, ADR); questo file descrive solo il gioco.

## Il gioco

Da scrivere: cosa è il gioco, come si gioca, cosa deve verificare un test di gameplay.

Il codice sta in `src/`: `setup` registra componenti, risorse, eventi e sistemi del gioco e
`GAME` è ciò che la CLI collega (design §3, ADR-0097). Ogni funzione nuova arriva con il suo
test (unitario, scenario o golden).

## Contenuti (`content/`, design §10)

| Cartella | Cosa contiene |
|----------|---------------|
| `raw/` | sorgenti grezzi degli asset (modelli, texture), in Git LFS |
| `processed/` | output della pipeline asset (`ferro import`) |
| `scenes/` | scene in RON; `scenes/empty.ron` è il punto di partenza |
| `prefabs/` | prefab con componenti e figli |
| `materials/` | materiali |
| `particles/` | effetti di particelle |
| `sounds/` | eventi sonori |
| `style/` | parametri di stile del look |
| `input/` | binding delle azioni (`input/bindings.ron`; senza, quelli di default dell'engine) |
| `scenarios/` | test di gameplay, con input da script o da registrazione (ADR-0072, ADR-0160, ADR-0162) |
| `golden/` | immagini di riferimento dei test visivi |

I formati si leggono con `ferro schema` (per esempio `ferro schema scene`).

## Comandi

Con più giochi collegati alla CLI ogni comando sui contenuti vuole `--game __GAME__`
(ADR-0099). Dopo `ferro new` va ricompilato `ferro`, che collega i giochi a tempo di
compilazione.

| Cosa | Comando |
|------|---------|
| Validare i contenuti | `cargo ferro --game __GAME__ validate` |
| Simulare headless | `cargo ferro --game __GAME__ sim scenes/empty.ron --ticks 128` |
| Ispezionare lo stato | `cargo ferro --game __GAME__ inspect scenes/empty.ron --tick 10` |
| Eseguire gli scenari | `cargo ferro --game __GAME__ scenario --all` |
| Giocare in finestra | `cargo ferro --game __GAME__ run scenes/empty.ron` |
| Giocare con la modalità live | `cargo ferro --game __GAME__ run scenes/empty.ron --live` |
| Leggere e cambiare la partita dal vivo | `cargo ferro live state.inspect`, `cargo ferro live state.set Componente.campo=valore` |
| Test della crate | `cargo test -p __GAME__` |

## Modalità live (ADR-0210)

`ferro run <scena> --live [--port P]` apre, mentre l'utente gioca, un socket JSON-RPC 2.0 solo
su `127.0.0.1`: indirizzo e token (nuovo a ogni partita) stanno in `out/live.json` (la cartella
di `--out`), e `ferro live <metodo> [PARAM...] [--out DIR]` li usa da solo. Un PARAM è
`nome=valore` (JSON, altrimenti testo) o un oggetto JSON.

| Metodo | Cosa fa |
|--------|---------|
| `handshake`, `version` | gioco, scena, tick, pausa, metodi; versione del protocollo |
| `state.inspect [entity=NOME]` | lo stato come `ferro inspect` |
| `state.query "<espressione>"` | le entità come `ferro query` |
| `state.set ASSEGNAMENTO...` | gli assegnamenti di `--set`, tutti o nessuno, scritti in `events.jsonl` come `LiveEdit` |
| `settings.get`, `settings.set` | le impostazioni del menu (`sensitivity`, `fov`, `volume`, `frame_cap`, `vsync`, `invert_y`, `crosshair_*`, ...; sensibilità e inversione dal prossimo mondo), `style.<campo>` (stile non salvato) |
| `screenshot [camera=C view=V width=W height=H]` | il prossimo frame (o una cattura offscreen) in `out/live/`, con il percorso del PNG |
| `pause`, `resume`, `step [ticks=N]` | pausa come Esc, ripresa, N tick in pausa |

Le richieste si applicano fra due tick e il thread di rete non tocca mai il mondo; una partita
che registra l'input (`--record`) rifiuta `state.set`. Un look da tenere va scritto nel file di
stile, che la ricarica a caldo applica.
"#;

/// A file to create, relative to the game's folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct File {
    /// Path under `games/<name>/`, with `/` separators.
    pub path: String,
    /// The text.
    pub text: String,
}

/// Every file of the game `name`, in a fixed order.
pub fn files(name: &str) -> Vec<File> {
    let file = |path: &str, text: &str| File {
        path: path.to_owned(),
        text: text.replace(PLACEHOLDER, name),
    };
    let mut files = vec![
        file("Cargo.toml", CARGO_TOML),
        file("CLAUDE.md", CLAUDE_MD),
        file("src/lib.rs", LIB_RS),
        file("tests/smoke.rs", SMOKE_RS),
    ];
    for folder in CONTENT_FOLDERS {
        if EMPTY_SCENE.starts_with(&format!("{folder}/")) {
            files.push(file(&format!("content/{EMPTY_SCENE}"), EMPTY_SCENE_RON));
        } else {
            files.push(file(&format!("content/{folder}/.gitkeep"), ""));
        }
    }
    files
}

#[cfg(test)]
mod tests {
    use super::{CONTENT_FOLDERS, files};

    #[test]
    fn every_file_has_the_name_and_every_folder_exists() {
        let made = files("demo_game");
        let paths: Vec<&str> = made.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(
            &paths[..4],
            ["Cargo.toml", "CLAUDE.md", "src/lib.rs", "tests/smoke.rs"]
        );
        for folder in CONTENT_FOLDERS {
            assert!(
                paths
                    .iter()
                    .any(|path| path.starts_with(&format!("content/{folder}/"))),
                "{folder}"
            );
        }
        assert!(paths.contains(&"content/scenes/empty.ron"));
        assert!(!paths.contains(&"content/scenes/.gitkeep"));
        for file in &made {
            assert!(!file.text.contains("__GAME__"), "{}", file.path);
            assert!(
                !file.text.contains('\r'),
                "{} has LF line endings",
                file.path
            );
        }
        let lib = &made[2].text;
        assert!(lib.contains("name: \"demo_game\","), "{lib}");
        assert!(made[3].text.contains("use demo_game::GAME;"));
        assert!(made[1].text.contains("cargo test -p demo_game"));
        let claude = &made[1].text;
        for live in [
            "`cargo ferro --game demo_game run scenes/empty.ron --live`",
            "## Modalità live (ADR-0210)",
            "`out/live.json`",
            "`state.set ASSEGNAMENTO...`",
        ] {
            assert!(claude.contains(live), "{live}");
        }
    }
}
