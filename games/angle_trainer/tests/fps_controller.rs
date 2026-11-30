//! The definition of done of M5 on the trainer's own content (design §11, ADR-0121): the player
//! of `prefabs/player.ron` on `scenes/fps_course.ron`, driven by scripted input through the
//! engine's replay (ADR-0140), walks, jumps and stops against the wall, checked tick by tick
//! against the movement values and the capsule of the prefab (where the feel is tuned), with the
//! same state hashes in two runs, after a restore and on every platform. The same course shows
//! the step height against the ledge, a running jump onto it, the eye that looks along the view
//! and a shot from it that hits the bot's head.

use angle_trainer::GAME;
use ferro_app::gameplay::{Eye, Hitscan, Shot, eye_rotation};
use ferro_app::{App, EngineInput, EngineOptions, Replay, engine};
use ferro_core::math::Vec3;
use ferro_core::{AssetPath, Hash64, StableHasher, Tick, TickRate, Transform};
use ferro_ecs::{Entity, Snapshot};
use ferro_input::{InputRecording, LookSettings, ScriptedInput, ViewAngles};
use ferro_physics::{CharacterController, MoveState, MovementParams};
use ferro_scene::Attachment;

/// The course of the FPS controller.
const COURSE: &str = "scenes/fps_course.ron";

/// The face of the wall towards the player (the wall spans z = -15 to -14).
const WALL_FACE_Z: f32 = -14.0;

/// The left face of the ledge (it spans x = 3 to 7) and its top.
const LEDGE_FACE_X: f32 = 3.0;
const LEDGE_TOP_Y: f32 = 0.6;

/// The tick the walk of [`walk_jump_wall`] jumps, running at full speed.
const JUMP_TICK: u64 = 96;

/// The tick the walk of [`walk_jump_wall`] lets go of the forward key, against the wall.
const RELEASE_TICK: u64 = 320;

/// Ticks of [`walk_jump_wall`].
const WALK_TICKS: u64 = 384;

/// State hash after the walk; Windows and Linux must agree (measured on both). M5's
/// `d1d0548c84bca70a` became `df3d5f0b091cbdb2` with the `Environment` change and the eye's
/// camera of ADR-0113, `5987547d5db2eed9` when the player got its health and its rifle
/// (ADR-0170), `3164ccbf80999039` with both, `71128d8197934d5f` with the player's shot effects
/// and the course's floor decal and smoke column of M8 (ADR-0156); on two branches then
/// `c7c8e1eaecfa61c4` with the course's light probes (ADR-0192) and `36b06e9303a8c89b` with the
/// eye's `AudioListener` (ADR-0179) and the bot's highlight (ADR-0180); this is the hash with
/// all of them.
const WALK_HASH: &str = "36b06e9303a8c89b";

/// Hash of the per-tick hashes of the walk, in order; Windows and Linux must agree (M5's
/// `d2f7211226497796`, `eeff30ac845eb3f3` after ADR-0113, `25502d90b72ee948` with the rifle,
/// `023561c801c4345a` with both, `e4220d502d0efc72` with the effects of M8; on two branches
/// then `ae86d875fdb7c8d9` with the light probes of ADR-0192 and `4ca6b8a630b51609` with the
/// listener of ADR-0179 and the bot's highlight; this is the chain with all of them).
const WALK_CHAIN: &str = "4ca6b8a630b51609";

fn script() -> ScriptedInput {
    ScriptedInput::new(TickRate::DEFAULT, LookSettings::default())
}

/// The script as a recording made with the trainer's bindings.
fn recording(script: &ScriptedInput) -> InputRecording {
    let bindings = engine::game_bindings(&GAME.content_root()).expect("the trainer's bindings");
    script.build(&bindings).expect("a valid script")
}

/// The M5 session: forward from tick 0, a jump at [`JUMP_TICK`], into the wall and against it
/// until [`RELEASE_TICK`], then standing still.
fn walk_jump_wall() -> InputRecording {
    recording(
        &script()
            .axis(0, "MoveForward", 1.0)
            .press(JUMP_TICK, "Jump")
            .release(JUMP_TICK + 1, "Jump")
            .axis(RELEASE_TICK, "MoveForward", 0.0)
            .length(WALK_TICKS),
    )
}

/// The app of the course replaying `recording`, right after loading.
fn course(recording: InputRecording) -> App {
    let options = EngineOptions {
        input: EngineInput::Replay(Replay::new(recording, "course")),
        ..EngineOptions::default()
    };
    let scene = AssetPath::parse(COURSE).expect("a valid path");
    GAME.scene_app_with(&GAME.content_root(), &scene, None, options)
        .unwrap_or_else(|error| panic!("{error}"))
        .app
}

fn entity(app: &App, name: &str) -> Entity {
    app.world()
        .find_by_name(name)
        .unwrap_or_else(|| panic!("no entity called {name}"))
}

/// The player's movement as the app has it from `prefabs/player.ron`, and what the checks
/// expect from it: they follow the file where the feel is tuned (ADR-0121), not the engine's
/// defaults.
#[derive(Debug, Clone, Copy)]
struct Feel {
    params: MovementParams,
    capsule: CharacterController,
    /// Seconds per tick.
    dt: f32,
}

impl Feel {
    /// The feel of the player in `app`.
    fn of(app: &App) -> Self {
        let player = entity(app, "player");
        let world = app.world();
        Self {
            params: *world
                .get::<MovementParams>(player)
                .expect("the prefab tunes the movement"),
            capsule: *world
                .get::<CharacterController>(player)
                .expect("the prefab's capsule"),
            dt: app.tick_rate().dt(),
        }
    }

    /// How far from the face of a wall the feet stop: the capsule's radius plus its skin.
    fn wall_gap(&self) -> f32 {
        self.capsule.radius + self.capsule.skin
    }

    /// How far above the ground the feet can be in the tick a fall counts as landed: the
    /// controller is grounded once the ground is within the fall of the tick, which is less
    /// than a tick at the take-off speed.
    fn landing_margin(&self) -> f32 {
        self.params.jump_velocity * self.dt
    }

    /// The arc of a jump from flat ground as the game loop integrates it (semi-implicit Euler,
    /// gravity already in the take-off tick, `ferro_physics::movement`): the highest point
    /// above the take-off and the ticks until the feet are back at its height.
    fn jump_arc(&self) -> (f32, u64) {
        let (gravity, dt) = (self.params.gravity, self.dt);
        let mut velocity = self.params.jump_velocity;
        let (mut height, mut apex, mut ticks) = (0.0_f32, 0.0_f32, 0_u64);
        while ticks < 10_000 {
            velocity -= gravity * dt;
            height += velocity * dt;
            apex = apex.max(height);
            ticks += 1;
            if height <= 0.0 {
                break;
            }
        }
        (apex, ticks)
    }

    /// The time in the air of the continuous arc, 2v/g (ADR-0041).
    fn air_time(&self) -> f32 {
        2.0 * self.params.jump_velocity / self.params.gravity
    }
}

/// The player after a tick.
#[derive(Debug, Clone, Copy)]
struct Sample {
    tick: u64,
    feet: Vec3,
    velocity: Vec3,
    grounded: bool,
}

impl Sample {
    fn horizontal_speed(&self) -> f32 {
        Vec3::new(self.velocity.x, 0.0, self.velocity.z).length()
    }
}

/// Runs the rest of the session and samples the player after every tick.
fn samples(app: &mut App, ticks: u64) -> Vec<Sample> {
    let player = entity(app, "player");
    (0..ticks)
        .map(|_| {
            let tick = app.current_tick().0;
            app.tick();
            let world = app.world();
            let feet = world
                .get::<Transform>(player)
                .expect("a transform")
                .translation;
            let state = world.get::<MoveState>(player).map(|state| *state);
            let state = state.expect("the character system adds the move state");
            Sample {
                tick,
                feet,
                velocity: state.velocity,
                grounded: state.grounded,
            }
        })
        .collect()
}

/// Checks the jump pressed at `jump_tick` from the floor in `run` (the samples of ticks 0, 1,
/// ...) against the arc of `feel`. It leaves the floor in the tick it is pressed, rises as high
/// as the integrated arc, stays in the air (the landing tick included) as long as that arc or a
/// tick less (the controller lands once the floor is within the fall of the tick, a few
/// centimetres above it) and as long as the continuous arc of ADR-0041 within 0.03 s, keeps its
/// horizontal speed, and stands on the floor the tick after landing.
fn assert_jump(run: &[Sample], jump_tick: u64, feel: &Feel) {
    let start = jump_tick as usize;
    let take_off = run[start - 1];
    let airborne: Vec<Sample> = run[start..]
        .iter()
        .copied()
        .take_while(|sample| !sample.grounded)
        .collect();
    assert_eq!(
        airborne.first().map(|s| s.tick),
        Some(jump_tick),
        "it leaves the floor in the tick it is pressed"
    );
    let air_ticks = airborne.len() as u64 + 1; // and the landing tick
    let air_seconds = air_ticks as f32 * feel.dt;
    let apex = airborne.iter().map(|s| s.feet.y).fold(0.0_f32, f32::max);
    let (arc_apex, arc_ticks) = feel.jump_arc();
    eprintln!(
        "jump: apex {apex} m (arc {arc_apex}), {air_ticks} ticks ({air_seconds} s) in the air \
         (arc {arc_ticks} ticks, continuous {} s)",
        feel.air_time()
    );
    assert!(
        (apex - arc_apex).abs() < 0.005,
        "apex {apex}, arc {arc_apex}"
    );
    assert!(
        air_ticks == arc_ticks || air_ticks + 1 == arc_ticks,
        "{air_ticks} ticks in the air, arc {arc_ticks}"
    );
    assert!(
        (air_seconds - feel.air_time()).abs() < 0.03,
        "air time {air_seconds} s, continuous {} s",
        feel.air_time()
    );
    for sample in &airborne {
        assert!(
            (sample.horizontal_speed() - take_off.horizontal_speed()).abs() < 0.02,
            "the air keeps the speed: {sample:?}"
        );
    }
    let landing = run[start + airborne.len()];
    assert!(
        landing.grounded && landing.feet.y < feel.landing_margin(),
        "{landing:?}"
    );
    let standing = run[start + airborne.len() + 1];
    assert!(
        standing.grounded && standing.feet.y.abs() < 1e-4,
        "{standing:?}"
    );
}

/// Runs `ticks` ticks and returns the state hash after each.
fn hashes(app: &mut App, ticks: u64) -> Vec<Hash64> {
    (0..ticks)
        .map(|_| {
            app.tick();
            app.world().state_hash().expect("hash")
        })
        .collect()
}

/// One hash of a run's per-tick hashes, in order.
fn chain(hashes: &[Hash64]) -> Hash64 {
    let mut hasher = StableHasher::new();
    for hash in hashes {
        hasher.write(hash.to_string().as_bytes());
    }
    hasher.finish()
}

#[test]
fn the_player_walks_jumps_and_stops_against_the_wall() {
    let mut app = course(walk_jump_wall());
    let feel = Feel::of(&app);
    let start = app
        .world()
        .get::<Transform>(entity(&app, "player"))
        .map(|t| t.translation);
    assert_eq!(start, Some(Vec3::ZERO), "the player starts at the origin");
    let run = samples(&mut app, WALK_TICKS);
    let run_speed = feel.params.run_speed;
    let stop_z = WALL_FACE_Z + feel.wall_gap();

    // Every tick: straight along -Z, never below the floor, never into the wall.
    for sample in &run {
        assert!(sample.feet.x.abs() < 1e-3, "straight ahead: {sample:?}");
        assert!(sample.feet.y > -1e-4, "never below the floor: {sample:?}");
        assert!(
            sample.feet.z > WALL_FACE_Z + feel.capsule.radius - 1e-3,
            "never into the wall: {sample:?}"
        );
    }

    // The run: on the floor, faster every tick up to the run speed.
    let ground = &run[..JUMP_TICK as usize];
    for pair in ground.windows(2) {
        let (before, after) = (pair[0], pair[1]);
        assert!(after.grounded && after.feet.y.abs() < 1e-4, "{after:?}");
        assert!(after.feet.z < before.feet.z, "forward is -Z: {after:?}");
        assert!(
            after.horizontal_speed() >= before.horizontal_speed() - 1e-4
                && after.horizontal_speed() <= run_speed + 1e-3,
            "speeding up to the run speed: {before:?} {after:?}"
        );
    }
    let take_off = run[JUMP_TICK as usize - 1];
    assert!(
        take_off.horizontal_speed() > 0.98 * run_speed,
        "full speed before the jump: {take_off:?}"
    );

    // The jump: the arc of the prefab's jump velocity and gravity, at full speed.
    assert_jump(&run, JUMP_TICK, &feel);

    // Into the wall: it stops at the capsule's radius and skin from the face and stays there
    // while the key is held, then stands still.
    let contact = run
        .iter()
        .position(|sample| sample.feet.z <= stop_z + 1e-3)
        .expect("the player reaches the wall");
    eprintln!(
        "wall reached at tick {}: {:?}",
        run[contact].tick, run[contact]
    );
    assert!(
        run[contact].tick < RELEASE_TICK - 32,
        "reached well before the release"
    );
    for sample in &run[contact..] {
        assert!(
            (sample.feet.z - stop_z).abs() < 2e-3,
            "it stays against the wall: {sample:?}"
        );
        assert!(
            sample.velocity.z.abs() < 1e-3,
            "no speed into it: {sample:?}"
        );
        assert!(sample.grounded, "{sample:?}");
    }
    let end = run.last().expect("samples");
    assert!(end.velocity.length() < 1e-3, "standing still: {end:?}");
}

#[test]
fn the_checks_follow_the_tuning_of_the_player() {
    // A standing jump with another impulse and gravity, as a tuned prefab (or `--set
    // player:MovementParams.jump_velocity=7`) gives them: the arc the checks expect moves with
    // the values.
    let mut app = course(recording(
        &script().press(10, "Jump").release(11, "Jump").length(160),
    ));
    let player = entity(&app, "player");
    let params = app
        .world_mut()
        .get_mut::<MovementParams>(player)
        .expect("the prefab tunes the movement");
    params.jump_velocity = 7.0;
    params.gravity = 20.0;
    let feel = Feel::of(&app);
    let (default_apex, default_ticks) = Feel {
        params: MovementParams::default(),
        ..feel
    }
    .jump_arc();
    let (apex, ticks) = feel.jump_arc();
    assert!(
        apex > default_apex + 0.1 && ticks + 3 < default_ticks,
        "higher and shorter: {apex} m in {ticks} ticks, by default {default_apex} m in \
         {default_ticks}"
    );
    let run = samples(&mut app, 160);
    assert_jump(&run, 10, &feel);
}

#[test]
fn the_walk_has_the_same_hashes_in_two_runs_and_on_every_platform() {
    let first = hashes(&mut course(walk_jump_wall()), WALK_TICKS);
    let second = hashes(&mut course(walk_jump_wall()), WALK_TICKS);
    assert_eq!(first, second);
    let last = *first.last().expect("hashes");
    let chained = chain(&first);
    eprintln!("course walk: final hash {last}, chain {chained}");
    assert_eq!(last.to_string(), WALK_HASH);
    assert_eq!(chained.to_string(), WALK_CHAIN);
}

#[test]
fn a_restored_walk_continues_with_the_same_hashes() {
    // Right after loading, running, in the air and against the wall.
    for warmup in [0, 64, JUMP_TICK + 40, 300] {
        let mut original = course(walk_jump_wall());
        hashes(&mut original, warmup);
        // `ferro inspect --tick` writes this file; `ferro sim --from` reads it back.
        let text = original
            .world()
            .snapshot()
            .expect("snapshot")
            .to_pretty_json();
        let snapshot = Snapshot::from_json(&text).expect("the file reads back");
        let mut restored = course(walk_jump_wall());
        restored.restore(&snapshot).expect("restore");
        let rest = WALK_TICKS - warmup;
        let expected = hashes(&mut original, rest);
        let continued = hashes(&mut restored, rest);
        if let Some(index) = expected.iter().zip(&continued).position(|(a, b)| a != b) {
            panic!(
                "restored after {warmup} ticks, it diverges at tick {}",
                warmup + index as u64
            );
        }
    }
}

#[test]
fn the_ledge_is_too_high_to_step_on_and_low_enough_to_jump_on() {
    // Strafing right into its face: a 0.6 m ledge is above the step height of the capsule.
    let mut walk = course(recording(&script().axis(0, "MoveRight", 1.0).length(160)));
    let feel = Feel::of(&walk);
    assert!(
        feel.capsule.step_height < LEDGE_TOP_Y,
        "the ledge is above the step height: {:?}",
        feel.capsule
    );
    let blocked = *samples(&mut walk, 160).last().expect("samples");
    assert!(
        (blocked.feet.x - (LEDGE_FACE_X - feel.wall_gap())).abs() < 2e-3,
        "stopped by its face: {blocked:?}"
    );
    assert!(
        blocked.feet.y.abs() < 1e-4 && blocked.grounded,
        "{blocked:?}"
    );

    // A running jump lands on top of it; letting go of the key there, the player stops on it.
    let jump = script()
        .axis(0, "MoveRight", 1.0)
        .press(30, "Jump")
        .release(31, "Jump")
        .axis(112, "MoveRight", 0.0)
        .length(200);
    let mut jumper = course(recording(&jump));
    let run = samples(&mut jumper, 200);
    let landing = run[31..]
        .iter()
        .position(|sample| sample.grounded)
        .map(|index| index + 31)
        .expect("it lands");
    eprintln!("landed on the ledge: {:?}", run[landing]);
    // As on the floor: grounded within the fall of the tick, standing on it the tick after.
    let (landed, standing) = (run[landing], run[landing + 1]);
    assert!(
        landed.feet.y >= LEDGE_TOP_Y - 1e-3 && landed.feet.y < LEDGE_TOP_Y + feel.landing_margin(),
        "{landed:?}"
    );
    assert!(
        (standing.feet.y - LEDGE_TOP_Y).abs() < 1e-3 && standing.feet.x > LEDGE_FACE_X,
        "on top of the ledge: {standing:?}"
    );
    let end = *run.last().expect("samples");
    assert!(
        (end.feet.y - LEDGE_TOP_Y).abs() < 1e-3 && end.grounded && end.velocity.length() < 1e-3,
        "{end:?}"
    );
    assert!(end.feet.x < LEDGE_FACE_X + 4.0, "still on it: {end:?}");
}

/// The height of the player's eye (`Hitscan::eye_height` of the prefab, where its child `eye`
/// sits: `tests/content.rs`).
fn eye_height(app: &App) -> f32 {
    app.world()
        .get::<Hitscan>(entity(app, "player"))
        .expect("the player's weapon")
        .eye_height
}

#[test]
fn the_eye_follows_the_body_and_looks_along_the_view() {
    // 500 counts left and 300 up at 0.028 degrees per count: 14 degrees of yaw, 8.4 of pitch.
    let session = script()
        .axis(0, "MoveForward", 1.0)
        .mouse(2, -500.0, -300.0)
        .length(40);
    let mut app = course(recording(&session));
    let player = entity(&app, "player");
    let eye = entity(&app, "player/eye");
    let height = eye_height(&app);
    assert!(app.world().contains::<Eye>(eye), "the prefab marks it");
    for _ in 0..40 {
        app.tick();
        let world = app.world();
        let view = *world.get::<ViewAngles>(player).expect("a view");
        let body = *world.get::<Transform>(player).expect("a transform");
        let placed = *world.get::<Transform>(eye).expect("a transform");
        let local = world.get::<Attachment>(eye).expect("attached").local;
        assert_eq!(local.rotation, eye_rotation(view), "the pitch of the view");
        assert_eq!(
            body.rotation,
            Transform::from_yaw_degrees(view.yaw).rotation
        );
        assert!(
            placed
                .translation
                .abs_diff_eq(body.translation + Vec3::new(0.0, height, 0.0), 1e-5),
            "on top of the body: {placed:?} {body:?}"
        );
        assert!(
            placed.forward().abs_diff_eq(view.forward(), 1e-5),
            "along the view: {:?} {:?}",
            placed.forward(),
            view.forward()
        );
    }
    let view = *app.world().get::<ViewAngles>(player).expect("a view");
    assert!(
        (view.yaw - 14.0).abs() < 1e-3 && (view.pitch - 8.4).abs() < 1e-3,
        "{view:?}"
    );
}

#[test]
fn a_shot_from_the_eye_hits_the_head_of_the_bot() {
    // bot_1 stands at (-3, 0, -10) with its head at the eye height, 16.70 degrees to the left of
    // the start view: the mouse counts that turn the view there at the session's sensitivity.
    let scene = GAME
        .load_scene(
            &GAME.content_root(),
            &AssetPath::parse(COURSE).expect("a valid path"),
        )
        .expect("the course loads");
    let bot_at = scene.entity("bot_1").expect("bot_1").world.translation;
    let target_yaw = (-bot_at.x).atan2(-bot_at.z).to_degrees();
    let counts = -target_yaw / LookSettings::default().sensitivity.degrees_per_count();
    // The second click waits for the rifle's fire interval (13 ticks, ADR-0170).
    let session = script()
        .mouse(4, counts, 0.0)
        .fire(8, 0.5, 0.5)
        .mouse(12, -counts, 0.0)
        .fire(24, 0.25, 0.5)
        .length(28);
    let mut app = course(recording(&session));
    let player = entity(&app, "player");
    let bot = entity(&app, "bot_1");
    let height = eye_height(&app);
    let mut shots = Vec::new();
    for _ in 0..28 {
        app.tick();
        shots.extend(app.world().events::<Shot>().iter().cloned());
    }
    assert_eq!(shots.len(), 2, "{shots:?}");
    let hit = &shots[0];
    assert_eq!((hit.by, hit.tick, hit.at), (player, Tick(8), 0.5));
    assert_eq!(hit.entity, Some(bot), "{hit:?}");
    assert_eq!(hit.part.as_deref(), Some("head"));
    assert!(
        hit.origin.abs_diff_eq(Vec3::new(0.0, height, 0.0), 1e-5),
        "from the eye: {hit:?}"
    );
    // Back to the start view, the second shot meets the wall 14 m ahead.
    let wall = entity(&app, "wall");
    let miss = &shots[1];
    assert_eq!(
        (miss.entity, miss.part.as_deref()),
        (Some(wall), None),
        "{miss:?}"
    );
    let distance = miss.distance.expect("a distance");
    assert!((distance - WALL_FACE_Z.abs()).abs() < 1e-3, "{miss:?}");
}
