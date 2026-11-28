//! Sub-tick hitscan shots in a range assembled from the subsystem crates (ADR-0009, ADR-0120):
//! a click hits the head where the screen showed it, walls stop shots, the nearest of two
//! targets in line is hit, the shooter never hits itself, misses are shots too, and every shot
//! is in `events.jsonl` with the names of the shooter and of what it hit.

mod common;

use std::fs;
use std::path::PathBuf;

use common::{
    EYE, HEAD_HEIGHT, HEAD_RADIUS, Slide, bot_hitboxes, entity, feet, look_at, range_app,
    recording, script, set_view, shots, spawn_bot, spawn_player, spawn_wall,
};
use ferro_app::gameplay::shot_filter;
use ferro_app::{EventLine, RunOptions, run_headless};
use ferro_core::Transform;
use ferro_core::math::Vec3;
use ferro_input::{Shown, ViewAngles};
use ferro_physics::{Ray, ShotHit};

/// Head center of a bot whose feet are at `feet`.
fn head(feet: Vec3) -> Vec3 {
    feet + Vec3::new(0.0, HEAD_HEIGHT, 0.0)
}

#[test]
fn a_click_hits_the_head_where_the_screen_showed_it() {
    // A bot crosses the view 10 m ahead at 0.1 m per tick (12.8 m/s, fast enough for the
    // screen and the tick to disagree by more than the head's radius). The player clicks in
    // tick 20 while the screen shows tick 19 at alpha 0.3, then in tick 30 with a frame two
    // ticks old (tick 28 at alpha 0.75), as after a frame that ran two ticks.
    let input = recording(
        &script()
            .fire(20, 0.5, Shown::new(1, 0.3))
            .fire(30, 0.25, Shown::new(2, 0.75))
            .length(32),
    );
    let mut app = range_app(
        |world| {
            spawn_player(world, Vec3::ZERO, ViewAngles::default())?;
            let bot = spawn_bot(world, "bot_1", Vec3::new(-2.0, 0.0, -10.0))?;
            world
                .insert(
                    bot,
                    Slide {
                        velocity: [12.8, 0.0, 0.0],
                        spin_degrees: 0.0,
                    },
                )
                .map(drop)
        },
        input,
    );
    let (player, bot) = (entity(&app, "player"), entity(&app, "bot_1"));
    // starts[k]: the bot's feet at the start of tick k (the state after tick k - 1).
    let mut starts = vec![feet(&app, bot)];
    for (click, shown_tick, alpha) in [(20_usize, 19_usize, 0.3_f32), (30, 28, 0.75)] {
        while starts.len() <= click {
            app.tick();
            assert!(shots(&app).is_empty(), "no click before tick {click}");
            starts.push(feet(&app, bot));
        }
        // What the screen showed: from the state after the tick before the shown one to the
        // state after it.
        let shown = head(starts[shown_tick].lerp(starts[shown_tick + 1], alpha));
        set_view(&mut app, player, look_at(EYE, shown));
        app.tick();
        starts.push(feet(&app, bot));

        let fired = shots(&app);
        assert_eq!(fired.len(), 1, "one click, one shot");
        let shot = &fired[0];
        assert_eq!(shot.tick.0, click as u64);
        assert_eq!((shot.by, shot.entity), (player, Some(bot)), "{shot:?}");
        assert_eq!(shot.part.as_deref(), Some("head"));
        assert!(
            shot.origin.abs_diff_eq(EYE, 1e-6),
            "the player stands still"
        );
        let point = shot.point.expect("a hit has a point");
        assert!(
            ((point - shown).length() - HEAD_RADIUS).abs() < 1e-3,
            "the ray enters the head drawn on screen: {point} vs {shown}"
        );
        let distance = shot.distance.expect("a hit has a distance");
        assert!((point - (shot.origin + shot.direction * distance)).length() < 1e-4);

        // At the tick the bot is elsewhere: more than a head's radius to the right, so the same
        // ray tested against the poses of the tick misses the head.
        let at_tick = head(feet(&app, bot));
        assert!(
            at_tick.x - shown.x > HEAD_RADIUS + 0.03,
            "{at_tick} vs {shown}"
        );
        let ray = Ray::new(shot.origin, shot.direction);
        let at_end = ferro_physics::ecs::hitscan_at_transforms(
            app.world(),
            ray,
            100.0,
            &shot_filter(player),
        );
        assert!(
            !matches!(&at_end, Some((target, ShotHit::Hitbox(hit))) if *target == bot && hit.hitbox == "head"),
            "{at_end:?}"
        );
    }
}

#[test]
fn a_wall_in_front_blocks_the_shot_until_it_is_gone() {
    let input = recording(
        &script()
            .fire(3, 0.5, Shown::new(1, 0.5))
            .fire(4, 0.5, Shown::new(1, 0.5))
            .length(6),
    );
    let mut app = range_app(
        |world| {
            spawn_player(world, Vec3::ZERO, ViewAngles::default())?;
            spawn_bot(world, "bot_1", Vec3::new(0.0, 0.0, -10.0))?;
            // 4 m wide and tall, its front face 4.9 m ahead.
            spawn_wall(
                world,
                "wall",
                Vec3::new(0.0, 2.0, -5.0),
                Vec3::new(2.0, 2.0, 0.1),
            )
            .map(drop)
        },
        input,
    );
    let (player, bot, wall) = (
        entity(&app, "player"),
        entity(&app, "bot_1"),
        entity(&app, "wall"),
    );
    for _ in 0..4 {
        app.tick();
    }
    let blocked = shots(&app);
    assert_eq!(blocked.len(), 1);
    assert_eq!(
        (blocked[0].entity, blocked[0].part.as_deref()),
        (Some(wall), None)
    );
    let distance = blocked[0].distance.expect("a distance");
    assert!((distance - 4.9).abs() < 1e-4, "{distance}");
    let normal = blocked[0].normal.expect("a normal");
    assert!(normal.abs_diff_eq(Vec3::Z, 1e-4), "{normal}");

    // Once the wall is gone the same aim reaches the head, already in the first tick after the
    // despawn, while the physics world still holds the wall's body (ADR-0042).
    assert!(app.world_mut().despawn(wall));
    app.tick();
    let through = shots(&app);
    assert_eq!(through.len(), 1);
    assert_eq!(
        (through[0].by, through[0].entity, through[0].part.as_deref()),
        (player, Some(bot), Some("head"))
    );
}

#[test]
fn of_two_targets_in_line_the_nearest_is_hit_and_never_the_shooter() {
    let input = recording(
        &script()
            .fire(2, 0.5, Shown::new(1, 1.0))
            .fire(5, 0.5, Shown::new(1, 1.0))
            .length(6),
    );
    let mut app = range_app(
        |world| {
            // The far bot comes first in entity order: distance decides, not the order.
            spawn_bot(world, "bot_far", Vec3::new(0.0, 0.0, -10.0))?;
            spawn_bot(world, "bot_near", Vec3::new(0.0, 0.0, -6.0))?;
            // The player has hitboxes too, and its eye is inside its own head.
            let player = spawn_player(world, Vec3::ZERO, ViewAngles::default())?;
            world.insert(player, bot_hitboxes()).map(drop)
        },
        input,
    );
    let (player, near, far) = (
        entity(&app, "player"),
        entity(&app, "bot_near"),
        entity(&app, "bot_far"),
    );
    for _ in 0..3 {
        app.tick();
    }
    let first = shots(&app);
    assert_eq!(first.len(), 1);
    assert_eq!(
        (first[0].entity, first[0].part.as_deref()),
        (Some(near), Some("head"))
    );
    let distance = first[0].distance.expect("a distance");
    assert!((distance - (6.0 - HEAD_RADIUS)).abs() < 1e-4, "{distance}");
    // The near bot steps aside between two ticks: the next frame shows it there.
    app.world_mut()
        .get_mut::<Transform>(near)
        .expect("the near bot")
        .translation
        .x = 2.0;
    for _ in 3..6 {
        app.tick();
    }
    let second = shots(&app);
    assert_eq!(second.len(), 1);
    assert_eq!((second[0].by, second[0].entity), (player, Some(far)));
}

/// A fresh directory under cargo's temporary directory for integration tests.
fn out_dir(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("ferro_app_gameplay")
        .join(name);
    let _ = fs::remove_dir_all(&dir);
    dir
}

#[test]
fn every_shot_is_logged_with_names_hits_and_misses_alike() {
    // Three clicks: at the bot's head, at the sky, and two in one tick at the bot.
    let input = recording(
        &script()
            .fire(4, 0.5, Shown::new(1, 0.5))
            .mouse_at(8, 0.1, 0.0, -1000.0)
            .fire(8, 0.4, Shown::new(1, 0.5))
            .mouse_at(8, 0.6, 0.0, 1000.0)
            .fire(12, 0.2, Shown::new(1, 0.5))
            .fire(12, 0.8, Shown::new(1, 0.5))
            .length(14),
    );
    let mut app = range_app(
        |world| {
            spawn_player(world, Vec3::ZERO, ViewAngles::default())?;
            spawn_bot(world, "bot_1", Vec3::new(0.0, 0.0, -10.0)).map(drop)
        },
        input,
    );
    let dir = out_dir("logged_shots");
    let options = RunOptions {
        ticks: 14,
        hash_every: None,
        out_dir: Some(dir.clone()),
        command: vec!["ferro".to_owned(), "test".to_owned()],
        scene: "test:range".to_owned(),
    };
    let report = run_headless(&mut app, &options).expect("the run");
    assert!(report.completed);
    let text = fs::read_to_string(dir.join("events.jsonl")).expect("the event log");
    let lines: Vec<EventLine> = text
        .lines()
        .map(|line| serde_json::from_str(line).expect("one event per line"))
        .filter(|line: &EventLine| line.kind == "Shot")
        .collect();
    // `tick by -> entity/part`, with `-` for what is missing.
    let summary: Vec<String> = lines
        .iter()
        .map(|line| {
            let or_dash = |text: Option<&str>| text.unwrap_or("-").to_owned();
            format!(
                "{} {} -> {}/{}",
                line.tick.0,
                or_dash(line.by.as_deref()),
                or_dash(line.entity.as_deref()),
                or_dash(line.data["part"].as_str())
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            "4 player -> bot_1/head",
            "8 player -> -/-",
            "12 player -> bot_1/head",
            "12 player -> bot_1/head",
        ]
    );
    // A miss still says where the shot went: up 28° from the eye, with no impact.
    let miss = &lines[1].data;
    assert_eq!(miss["entity"], serde_json::Value::Null);
    assert_eq!(miss["point"], serde_json::Value::Null);
    assert_eq!(miss["distance"], serde_json::Value::Null);
    let pitch = miss["direction"][1].as_f64().expect("a direction");
    assert!(
        (pitch - 28.0_f64.to_radians().sin()).abs() < 1e-5,
        "{pitch}"
    );
    assert_eq!(miss["at"], serde_json::json!(0.4));
    // Two clicks in a tick: two shots in the order of the clicks.
    assert_eq!(lines[2].data["at"], serde_json::json!(0.2));
    assert_eq!(lines[3].data["at"], serde_json::json!(0.8));
    assert!(lines[2].seq < lines[3].seq);
}
