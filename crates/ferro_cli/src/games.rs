//! The games linked into the binary (ADR-0005, ADR-0097) and the game and content folder a
//! command works on (`--game`, `--content`, ADR-0099).

use std::path::{Path, PathBuf};

use ferro_app::Game;
use ferro_core::{AssetPath, ContentError, ContentRoot, suggest};

use crate::cli::GlobalArgs;
use crate::output::Failure;

/// Every game linked into `ferro`, sorted by name; `ferro new` adds a game between the
/// markers (ADR-0161).
pub const GAMES: &[Game] = &[
    // ferro-new: games begin
    angle_trainer::GAME,
    blackout::GAME,
    kinetic_run::GAME,
    neon_gauntlet::GAME,
    ricochet_lab::GAME,
    // ferro-new: games end
];

/// The game a command uses and its content folder.
#[derive(Debug, Clone)]
pub struct Project {
    /// The game: its components, resources, events and systems.
    pub game: Game,
    /// The content folder: `--content`, or the game's own.
    root: ContentRoot,
    /// Whether the folder was given with `--content`.
    custom: bool,
}

impl Project {
    /// The game chosen with `--game` (the only linked game by default) and its content folder
    /// (`--content` replaces it).
    pub fn select(global: &GlobalArgs) -> Result<Self, Failure> {
        let game = match global.game.as_deref() {
            Some(name) => find(GAMES, name)?,
            None => only_game(GAMES)?,
        };
        let (root, custom) = match &global.content {
            Some(dir) => (ContentRoot::new(dir.clone()), true),
            None => (game.content_root(), false),
        };
        Ok(Self { game, root, custom })
    }

    /// The content folder, which must exist.
    pub fn content(&self) -> Result<&ContentRoot, Failure> {
        let dir = self.root.path();
        if dir.is_dir() {
            Ok(&self.root)
        } else {
            let origin = if self.custom {
                "given with --content".to_owned()
            } else {
                format!("of the game `{}`", self.game.name)
            };
            Err(Failure::not_found(format!(
                "the content folder `{}` ({origin}) does not exist or is not a folder",
                dir.display()
            )))
        }
    }

    /// What `arg` names in the content folder: a content path (`scenes/range_a.ron`; a trailing
    /// `/` or `\` is ignored, as shell completion adds it to folders), a path of the file
    /// system that lies inside the content folder, or the content folder itself (its path, or
    /// `.` inside it). A content path that names nothing is returned as written, so that the
    /// caller reports it with a "did you mean".
    pub fn content_arg(&self, arg: &str) -> Result<ContentArg, Failure> {
        let root = self.content()?;
        let trimmed = arg.trim_end_matches(['/', '\\']);
        let parsed = AssetPath::parse(if trimmed.is_empty() { arg } else { trimmed });
        if let Ok(path) = &parsed
            && exists(root, path)
        {
            return Ok(ContentArg::Path(path.clone()));
        }
        if let Some(found) = inside(root.path(), Path::new(arg)) {
            return Ok(found);
        }
        parsed.map(ContentArg::Path).map_err(|err| {
            Failure::usage(format!(
                "`{arg}` is not a path in the content folder `{}`: {err}",
                root.path().display()
            ))
        })
    }

    /// `arg` as a path in the content folder ([`Project::content_arg`]); the content folder
    /// itself is a usage error.
    pub fn content_path(&self, arg: &str) -> Result<AssetPath, Failure> {
        match self.content_arg(arg)? {
            ContentArg::Path(path) => Ok(path),
            ContentArg::Root => Err(Failure::usage(format!(
                "`{arg}` is the content folder itself; name a file in it, such as \
                 `scenes/range_a.ron`"
            ))),
        }
    }
}

/// What a path on the command line names in the content folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContentArg {
    /// The content folder itself.
    Root,
    /// A file or folder in it (or a content path that names nothing).
    Path(AssetPath),
}

/// Whether `path` names a file or a folder under `root`, with this letter case.
fn exists(root: &ContentRoot, path: &AssetPath) -> bool {
    matches!(
        root.resolve(path),
        Ok(_) | Err(ContentError::NotAFile { .. })
    )
}

/// What `file`, a path of the file system, is in the folder `root`: the folder itself, or a
/// content path; `None` outside it.
fn inside(root: &Path, file: &Path) -> Option<ContentArg> {
    let root = std::fs::canonicalize(root).ok()?;
    let file: PathBuf = std::fs::canonicalize(file).ok()?;
    if file == root {
        return Some(ContentArg::Root);
    }
    ContentRoot::new(root)
        .asset_path_of(&file)
        .map(ContentArg::Path)
}

/// The game of `games` (the linked ones) called `name`.
fn find(games: &[Game], name: &str) -> Result<Game, Failure> {
    games
        .iter()
        .find(|game| game.name == name)
        .copied()
        .ok_or_else(|| {
            let names: Vec<&str> = games.iter().map(|game| game.name).collect();
            let hint = suggest(name, names.iter().copied())
                .map(|close| format!("did you mean `{close}`? "))
                .unwrap_or_default();
            Failure::usage(format!(
                "unknown game `{name}`; {hint}linked games: {}",
                names.join(", ")
            ))
        })
}

/// The game used without `--game`: the only one of `games` (the linked ones).
fn only_game(games: &[Game]) -> Result<Game, Failure> {
    match games {
        [game] => Ok(*game),
        [] => Err(Failure::usage(
            "no game is linked into this `ferro`: create one with `ferro new <name>` and rebuild",
        )),
        _ => {
            let names: Vec<&str> = games.iter().map(|game| game.name).collect();
            Err(Failure::usage(format!(
                "several games are linked; choose one with --game: {}",
                names.join(", ")
            )))
        }
    }
}

/// The tests choose the trainer with `--game`, as with several games linked (ADR-0161): they
/// hold whatever games `ferro new` adds to [`GAMES`].
#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use ferro_app::Game;

    use super::{ContentArg, GAMES, Project, find, only_game};
    use crate::cli::{GlobalArgs, LogLevel};

    fn global(game: Option<&str>, content: Option<PathBuf>) -> GlobalArgs {
        GlobalArgs {
            json: false,
            log_level: LogLevel::Info,
            game: game.map(str::to_owned),
            content,
        }
    }

    /// A game called `name` with nothing in it.
    fn game(name: &'static str) -> Game {
        Game {
            name,
            description: "a game of the tests",
            content_dir: "unused",
            setup: |_| {},
        }
    }

    /// The name of the game found, or the message of the failure.
    fn named(found: Result<Game, crate::output::Failure>) -> Result<&'static str, String> {
        found
            .map(|game| game.name)
            .map_err(|failure| failure.message)
    }

    #[test]
    fn the_only_game_is_the_default_and_several_need_a_choice() {
        assert!(
            GAMES.iter().any(|game| game.name == "angle_trainer"),
            "the trainer is linked"
        );
        assert_eq!(named(only_game(&[game("solo")])), Ok("solo"));
        let two = [game("arena"), game("solo")];
        let failure = only_game(&two).expect_err("which one?");
        assert_eq!(failure.kind, "usage");
        assert_eq!(
            failure.message,
            "several games are linked; choose one with --game: arena, solo"
        );
        assert_eq!(named(find(&two, "solo")), Ok("solo"));
        assert!(only_game(&[]).is_err());
    }

    #[test]
    fn unknown_games_are_listed_with_the_closest_name() {
        let project =
            Project::select(&global(Some("angle_trainer"), None)).expect("the trainer is linked");
        assert_eq!(project.game.name, "angle_trainer");
        let failure = Project::select(&global(Some("angle_trainr"), None)).expect_err("typo");
        assert_eq!(failure.kind, "usage");
        assert!(
            failure.message.starts_with(
                "unknown game `angle_trainr`; did you mean `angle_trainer`? linked games: "
            ),
            "{}",
            failure.message
        );
        let two = [game("arena"), game("solo")];
        assert_eq!(
            named(find(&two, "sol")),
            Err("unknown game `sol`; did you mean `solo`? linked games: arena, solo".to_owned())
        );
    }

    #[test]
    fn content_paths_are_relative_to_the_content_folder_or_inside_it() {
        let project = Project::select(&global(Some("angle_trainer"), None)).expect("the trainer");
        let root = project
            .content()
            .expect("the trainer's content exists")
            .clone();
        let scene = project
            .content_path("scenes/range_a.ron")
            .expect("a content path");
        assert_eq!(scene.path(), "scenes/range_a.ron");
        let on_disk = root.path().join("scenes").join("range_a.ron");
        let from_disk = project
            .content_path(on_disk.to_str().expect("UTF-8 path"))
            .expect("a file inside the content folder");
        assert_eq!(from_disk, scene);
        assert_eq!(
            project.content_path("scenes").expect("a folder").path(),
            "scenes"
        );
        let missing = project.content_path("scenes/nope.ron").expect("as written");
        assert_eq!(missing.path(), "scenes/nope.ron");
        assert!(project.content_path("../outside.ron").is_err());
        for folder in ["scenes/", "scenes\\", "scenes//"] {
            assert_eq!(
                project
                    .content_path(folder)
                    .expect("a trailing separator")
                    .path(),
                "scenes",
                "{folder}"
            );
        }
        assert!(project.content_path("/").is_err(), "not the content root");
        let itself = root.path().to_str().expect("UTF-8 path");
        assert_eq!(
            project.content_arg(itself).expect("the folder"),
            ContentArg::Root
        );
        let with_slash = format!("{itself}/");
        assert_eq!(
            project.content_arg(&with_slash).expect("the folder"),
            ContentArg::Root
        );
        let failure = project.content_path(itself).expect_err("not a file");
        assert_eq!(failure.kind, "usage");
        assert!(
            failure.message.contains("is the content folder itself"),
            "{}",
            failure.message
        );
    }

    #[test]
    fn a_missing_content_folder_is_not_found() {
        let project = Project::select(&global(
            Some("angle_trainer"),
            Some(PathBuf::from("no/such/folder")),
        ))
        .expect("game");
        let failure = project.content().expect_err("missing");
        assert_eq!(failure.kind, "not_found");
        assert!(
            failure.message.contains("given with --content"),
            "{}",
            failure.message
        );
    }
}
