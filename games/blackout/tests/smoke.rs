//! Smoke test verifying both Blackout stealth sectors load and tick cleanly.

use blackout::GAME;
use ferro_app::EngineOptions;
use ferro_core::AssetPath;

#[test]
fn both_sectors_load_and_run() {
    let root = GAME.content_root();
    for path in ["scenes/vault_sector.ron", "scenes/server_wing.ron"] {
        let scene = AssetPath::parse(path).expect("valid scene path");
        let mut built = GAME
            .scene_app_with(&root, &scene, None, EngineOptions::default())
            .expect("sector loads");
        for _ in 0..8 {
            built.app.tick();
        }
    }
}
