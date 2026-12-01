//! Smoke test verifying both Ricochet Lab test chambers load and tick cleanly.

use ferro_app::EngineOptions;
use ferro_core::AssetPath;
use ricochet_lab::GAME;

#[test]
fn both_chambers_load_and_run() {
    let root = GAME.content_root();
    for path in [
        "scenes/chamber_demolition.ron",
        "scenes/chamber_ricochet.ron",
    ] {
        let scene = AssetPath::parse(path).expect("valid scene path");
        let mut built = GAME
            .scene_app_with(&root, &scene, None, EngineOptions::default())
            .expect("chamber loads");
        for _ in 0..8 {
            built.app.tick();
        }
    }
}
