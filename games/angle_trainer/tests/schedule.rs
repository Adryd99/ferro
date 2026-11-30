//! The order of the trainer's systems among the engine's (ADR-0121, ADR-0140, ADR-0170,
//! ADR-0172, ADR-0173, ADR-0178, ADR-0179, ADR-0180): the session, the trigger and the dead
//! player's idle intent after the eye's pitch and before the engine fires; damage, bots,
//! statistics, the end of rounds, the fall of dead bots, the player's feedback and the sounds'
//! requests after the shots, before the physics and the audio systems; the start of the next
//! round after the physics, before the transforms propagate.

use angle_trainer::GAME;
use ferro_app::Phase;

#[test]
fn the_trainer_systems_run_in_their_places() {
    let app = GAME
        .builder()
        .build()
        .unwrap_or_else(|error| panic!("{error}"));
    let of = |phase: Phase| -> Vec<String> {
        app.systems()
            .into_iter()
            .filter(|system| system.phase == phase)
            .map(|system| system.name)
            .collect()
    };
    assert_eq!(
        of(Phase::PreUpdate),
        [
            "gameplay_eye_pitch",
            "trainer_session",
            "trainer_trigger",
            "trainer_dead_player"
        ]
    );
    assert_eq!(
        of(Phase::Gameplay),
        [
            "gameplay_fire_hitscan",
            "trainer_damage",
            "bot_peek",
            "bot_sight",
            "bot_fire",
            "trainer_stats",
            "trainer_round_end",
            "trainer_fall",
            "trainer_feedback",
            "trainer_sounds"
        ]
    );
    assert_eq!(
        of(Phase::Physics),
        [
            "physics_sync",
            "physics_characters",
            "physics_step",
            "physics_write_back",
            "trainer_round_start"
        ]
    );
    assert_eq!(
        of(Phase::PostUpdate).first().map(String::as_str),
        Some("propagate_transforms"),
        "after the round start: the placed eye and weapon follow at the end of the tick"
    );
    assert!(
        of(Phase::PostUpdate).contains(&"audio_requests".to_owned()),
        "the sounds asked for in Gameplay play in the same tick (ADR-0063, ADR-0179)"
    );
    let registry = app.world().registry();
    for component in [
        "Angle",
        "BotRound",
        "Difficulty",
        "Fallen",
        "Feedback",
        "SessionPlan",
        "SessionState",
        "SessionStats",
        "Settings",
        "Weapon",
        "WeaponState",
    ] {
        assert!(registry.contains(component), "{component}");
        assert!(
            registry.schema(component).is_ok(),
            "{component} has a schema"
        );
    }
    let events = registry.event_names();
    for event in [
        "BotShot",
        "Damage",
        "Kill",
        "ReloadStarted",
        "RoundEnded",
        "RoundStarted",
        "SessionEnded",
    ] {
        assert!(events.contains(&event), "{event}");
    }
}
