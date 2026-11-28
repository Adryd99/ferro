//! End to end: bindings file → raw events → frames → recording file → replay, and the
//! checked-in sample recording (the format documented in ADR-0051).

use std::path::Path;

use ferro_core::math::Vec2;
use ferro_core::{Severity, Tick, TickRate};
use ferro_input::{
    Bindings, InputAccumulator, InputFrame, InputRecorder, InputRecording, InputSource, Key,
    LookSettings, MouseButton, RawEvent, RawInput, ReplaySource, ScriptedInput, Sensitivity, Shown,
    ViewAngles, render_view,
};

fn data(name: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data")
        .join(name)
}

fn bindings() -> Bindings {
    Bindings::load(&data("bindings.ron")).expect("the sample bindings are valid")
}

/// Valorant 0.4: 0.028° per count.
fn look() -> LookSettings {
    LookSettings::new(Sensitivity::from_degrees_per_count(0.028).expect("valid"))
}

/// The script behind `tests/data/sample.input.ron`.
fn sample_script() -> ScriptedInput {
    ScriptedInput::new(TickRate::DEFAULT, look())
        .press(0, "Walk")
        .axis(0, "MoveForward", 1.0)
        .mouse(10, 12.0, -3.0)
        .mouse_at(12, 0.25, 8.0, -2.0)
        .fire(12, 0.375, 0.4)
        .mouse_at(12, 0.75, 4.0, -1.0)
        // A second shot just after the end of tick 12, before the next frame was drawn.
        .fire(13, 0.05, Shown::new(2, 0.4))
        .axis(20, "MoveForward", 0.0)
        .release(24, "Walk")
        .click(30, "Jump", 0.5, 1.0)
        .length(64)
}

#[test]
fn sample_recording_matches_its_script() {
    let bindings = bindings();
    let built = sample_script().build(&bindings).expect("valid script");
    let text = built.to_ron().expect("serialize");
    let path = data("sample.input.ron");
    let on_disk = std::fs::read_to_string(&path).expect("sample recording");
    assert_eq!(
        text, on_disk,
        "the writer's format changed: check the new text and update tests/data/sample.input.ron"
    );
    let loaded = InputRecording::load(&path).expect("valid recording");
    assert_eq!(loaded, built);
    assert!(
        loaded
            .check(&bindings, TickRate::DEFAULT, &look(), "sample.input.ron")
            .is_empty()
    );

    let shot = loaded.frame(Tick(12)).expect("inside the session");
    let fire: Vec<_> = shot.presses_of("Fire").collect();
    assert_eq!(fire.len(), 1);
    assert_eq!(
        (
            fire[0].at,
            fire[0].mouse,
            fire[0].ticks_behind,
            fire[0].alpha
        ),
        (0.375, [8.0, -2.0], 1, 0.4)
    );
    assert_eq!(shot.mouse, [12.0, -3.0]);
    let late = loaded.frame(Tick(13)).expect("inside the session");
    let late_shot = &late.presses[0];
    assert_eq!(late_shot.shown(), Shown::new(2, 0.4));
    assert_eq!(
        late_shot.shown_tick(late.tick),
        fire[0].shown_tick(shot.tick),
        "both shots saw the same frame"
    );
    assert!(loaded.frame(Tick(15)).expect("inside").is_held("Walk"));
    assert!(!loaded.frame(Tick(25)).expect("inside").is_held("Walk"));
    for idle in [11, 13, 14] {
        let frame = loaded.frame(Tick(idle)).expect("inside");
        assert_eq!(frame.axis2("Look"), Vec2::ZERO, "tick {idle} has no motion");
    }
}

/// What the screen showed in the live session: a frame is drawn before most ticks; before
/// every seventh tick none is, so clicks then see a frame one more tick behind.
fn draws_a_frame_before(tick: u64) -> bool {
    tick % 7 != 3
}

#[test]
fn live_session_records_and_replays_identically() {
    let bindings = bindings();
    let mut live = InputAccumulator::new(bindings.clone());
    let mut recorder = InputRecorder::new(TickRate::DEFAULT, &bindings, look());
    let mut frames = Vec::new();
    for tick in 0..512_u64 {
        if draws_a_frame_before(tick) {
            live.set_shown(Tick(tick), (tick % 5) as f32 / 5.0);
        }
        let phase = tick as f32 * 0.1;
        let events = match tick {
            3 => vec![RawEvent::new(0.2, RawInput::key_down(Key::KeyW))],
            100..=180 => {
                let mut events = vec![RawEvent::new(
                    0.05,
                    RawInput::motion(phase.sin() * 9.0, phase.cos() * -4.0),
                )];
                if tick % 10 == 0 {
                    events.push(RawEvent::new(0.5, RawInput::mouse_down(MouseButton::Left)));
                    events.push(RawEvent::new(0.6, RawInput::motion(0.5, 0.25)));
                    events.push(RawEvent::new(0.9, RawInput::mouse_up(MouseButton::Left)));
                }
                events
            }
            200 => vec![RawEvent::new(0.0, RawInput::Wheel { notches: -1.0 })],
            300 => vec![RawEvent::new(0.4, RawInput::key_down(Key::ShiftLeft))],
            400 => vec![RawEvent::new(0.1, RawInput::FocusLost)],
            _ => Vec::new(),
        };
        live.push_all(events);
        let frame = live.finish_tick(Tick(tick));
        recorder.record(&frame).expect("consecutive ticks");
        frames.push(frame);
    }
    let behind: Vec<u32> = frames
        .iter()
        .flat_map(|frame| frame.presses_of("Fire"))
        .map(|press| press.ticks_behind)
        .collect();
    assert!(
        behind.contains(&1) && behind.contains(&2),
        "both cases occur: {behind:?}"
    );
    let recording = recorder.finish();
    assert!(
        recording.frames.len() < 120,
        "sparse: {} of 512 ticks stored",
        recording.frames.len()
    );

    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("recordings").join("session.input.ron");
    recording.save(&path).expect("save");
    let loaded = InputRecording::load(&path).expect("load");
    assert!(
        loaded
            .check(&bindings, TickRate::DEFAULT, &look(), "session.input.ron")
            .is_empty()
    );

    let mut replay = ReplaySource::new(loaded);
    for frame in &frames {
        assert_eq!(&replay.frame(frame.tick), frame, "tick {}", frame.tick.0);
    }
    assert!(replay.is_finished(Tick(512)));
}

#[test]
fn rebinding_keeps_recordings_playable_with_a_warning() {
    let recording = sample_script().build(&bindings()).expect("valid");
    let remapped = std::fs::read_to_string(data("bindings.ron"))
        .expect("bindings")
        .replace("Key(\"ShiftLeft\")", "Key(\"AltLeft\")");
    let remapped = Bindings::from_ron(&remapped, "remapped.ron").expect("valid");
    let problems = recording.check(&remapped, TickRate::DEFAULT, &look(), "sample.input.ron");
    assert_eq!(problems.len(), 1);
    assert_eq!(problems[0].severity, Severity::Warning);
    assert_eq!(problems[0].field.as_deref(), Some("bindings_hash"));
}

#[test]
fn replays_need_the_recorded_look_settings() {
    let recording = sample_script().build(&bindings()).expect("valid");
    let cs2 = LookSettings::new(Sensitivity::cs2(1.0).expect("valid"));
    let problems = recording.check(&bindings(), TickRate::DEFAULT, &cs2, "sample.input.ron");
    assert_eq!(problems.len(), 1);
    assert!(problems[0].is_error());
    assert_eq!(problems[0].field.as_deref(), Some("look"));
    assert!(
        recording
            .check(
                &bindings(),
                TickRate::DEFAULT,
                &recording.look,
                "sample.input.ron"
            )
            .is_empty(),
        "a replay runs with the settings in the header"
    );
}

#[test]
fn view_turns_between_ticks_and_the_shot_uses_the_aim_at_the_click() {
    let look = look();
    let mut live = InputAccumulator::new(bindings());
    let start = ViewAngles::new(90.0, 0.0);
    live.push(RawEvent::new(0.2, RawInput::motion(100.0, 0.0)));
    let seen_at_click = render_view(start, live.pending_mouse_delta(), &look);
    live.push(RawEvent::new(0.3, RawInput::mouse_down(MouseButton::Left)));
    live.push(RawEvent::new(0.8, RawInput::motion(50.0, 0.0)));
    let frame: InputFrame = live.frame(Tick(0));
    let aim = start.at_press(&frame.presses[0], &look);
    assert_eq!(aim, seen_at_click);
    assert!(
        (aim.yaw - 87.2).abs() < 1e-4,
        "100 counts × 0.028° = 2.8° right: {aim:?}"
    );
    let end_of_tick = start.rotated(frame.mouse_delta(), &look);
    assert!((end_of_tick.yaw - 85.8).abs() < 1e-4, "{end_of_tick:?}");
}
