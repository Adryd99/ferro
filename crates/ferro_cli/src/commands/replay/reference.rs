//! The state hashes of a previous run (`hashes.jsonl`, ADR-0014) that `ferro replay --check`
//! compares tick by tick (ADR-0122).

use std::collections::BTreeMap;
use std::path::Path;

use ferro_app::TickHash;
use ferro_core::{AssetPath, Diagnostic, Hash64, Tick};

use crate::games::Project;
use crate::output::Failure;

/// The shape of one line, for diagnostics.
const LINE_FORMAT: &str = r#"{"tick":N,"hash":"<16 hexadecimal digits>"}"#;

/// How a previous run writes the reference, for messages.
const HOW_TO_WRITE: &str = "give the hashes.jsonl of a previous run (`ferro replay --hash-every \
                            1 --out DIR`, or `ferro sim --input`)";

/// The per-tick hashes of a previous run, by tick, with the line of each.
#[derive(Debug, Clone, PartialEq)]
pub struct Reference {
    /// The file: its content path, or its path on disk as given (with `/`).
    pub file: String,
    hashes: BTreeMap<Tick, (Hash64, u32)>,
}

impl Reference {
    /// Reads the reference `arg` names, resolved as the recording argument is (ADR-0122): a
    /// content path (`recordings/a.hashes.jsonl`) if that file exists in the content folder,
    /// otherwise a file on disk (a relative path starts from the current directory).
    ///
    /// # Errors
    ///
    /// `not_found` when it is neither, `usage` for a folder on disk, `io` for an unreadable
    /// file and `validation` for a file that is not a list of state hashes ([`Reference::parse`]).
    pub fn locate(project: &Project, arg: &str) -> Result<Self, Failure> {
        let root = project.content()?;
        if let Ok(path) = project.content_path(arg)
            && root.exists(&path)
        {
            let text = root.read_to_string(&path).map_err(|error| {
                Failure::io(format!("cannot read the hashes `{path}`: {error}"))
            })?;
            return Self::parse(&text, &path.to_string());
        }
        let file = arg.replace('\\', "/");
        let on_disk = Path::new(arg);
        if on_disk.is_dir() {
            return Err(Failure::usage(format!(
                "`{file}` is a folder: give the hashes.jsonl of the run (`{}/hashes.jsonl`)",
                file.trim_end_matches('/')
            )));
        }
        if !on_disk.is_file() {
            let hint = AssetPath::parse(arg)
                .ok()
                .and_then(|path| root.resolve(&path).err())
                .map(|error| format!(" ({error})"))
                .unwrap_or_default();
            return Err(Failure::not_found(format!(
                "the hashes to check against, `{file}`, are neither a file of the content folder \
                 `{}`{hint} nor a file on disk (a relative path starts from the current \
                 directory): {HOW_TO_WRITE}",
                root.path().display()
            )));
        }
        let text = std::fs::read_to_string(on_disk)
            .map_err(|error| Failure::io(format!("cannot read `{file}`: {error}")))?;
        Self::parse(&text, &file)
    }

    /// Parses the text of a `hashes.jsonl` named `file`: one `{"tick":N,"hash":"..."}` line per
    /// hashed tick, ticks increasing.
    ///
    /// # Errors
    ///
    /// A `validation` failure with one diagnostic per bad line (file, line, expected, found),
    /// and for a file without hashes.
    pub fn parse(text: &str, file: &str) -> Result<Self, Failure> {
        let mut hashes = BTreeMap::new();
        let mut problems = Vec::new();
        let mut last: Option<Tick> = None;
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        for (index, line) in text.lines().enumerate() {
            let number = u32::try_from(index + 1).unwrap_or(u32::MAX);
            let at = |diagnostic: Diagnostic| diagnostic.in_file(file).at(number, 1);
            if line.trim().is_empty() {
                continue;
            }
            let entry: TickHash = match serde_json::from_str(line) {
                Ok(entry) => entry,
                Err(error) => {
                    problems.push(at(Diagnostic::error(format!(
                        "line {number} is not a state hash: {error}"
                    ))
                    .expected(LINE_FORMAT)
                    .found(shorten(line))));
                    continue;
                }
            };
            if let Some(previous) = last.filter(|previous| entry.tick <= *previous) {
                problems.push(at(Diagnostic::error(format!(
                    "tick {} comes after tick {}: the ticks of a hashes.jsonl increase",
                    entry.tick.0, previous.0
                ))
                .field("tick")
                .expected(format!("a tick after {}", previous.0))
                .found(entry.tick.0.to_string())));
                continue;
            }
            last = Some(entry.tick);
            hashes.insert(entry.tick, (entry.hash, number));
        }
        if problems.is_empty() && hashes.is_empty() {
            problems.push(
                Diagnostic::error("the file has no state hash to compare with")
                    .in_file(file)
                    .expected(LINE_FORMAT)
                    .found("no lines"),
            );
        }
        if !problems.is_empty() {
            let count = problems.len();
            let plural = if count == 1 { "" } else { "s" };
            return Err(Failure::validation(
                format!("cannot read the hashes to check against, `{file}`: {count} error{plural}"),
                problems,
            ));
        }
        Ok(Self {
            file: file.to_owned(),
            hashes,
        })
    }

    /// The hash of the state at `tick` in the previous run, if it was recorded.
    pub fn at(&self, tick: Tick) -> Option<Hash64> {
        self.hashes.get(&tick).map(|(hash, _)| *hash)
    }

    /// How many ticks have a hash.
    pub fn count(&self) -> usize {
        self.hashes.len()
    }

    /// Checks that the reference is a whole run of a replay of `recording`, `ticks` ticks long
    /// (ticks 0 to `ticks` - 1): no hash after its end (those are not of this recording), and
    /// the hash of its last tick, which every run that completed wrote (whatever its
    /// `--hash-every`), so that a run that stopped early cannot pass for a check of the whole
    /// replay.
    ///
    /// # Errors
    ///
    /// A `validation` failure at the line of the first tick beyond the replay, or at the last
    /// line of a reference that ends before the replay does.
    pub fn fits(&self, ticks: u64, recording: &str) -> Result<(), Failure> {
        let last = ticks.saturating_sub(1);
        if let Some((tick, (_, line))) = self.hashes.range(Tick(ticks)..).next() {
            let diagnostic = Diagnostic::error(format!(
                "tick {} is after the end of the recording `{recording}` ({ticks} ticks, 0 to \
                 {last})",
                tick.0
            ))
            .in_file(&self.file)
            .at(*line, 1)
            .field("tick")
            .expected(format!("a tick of the replay, at most {last}"))
            .found(tick.0.to_string());
            return Err(Failure::validation(
                format!(
                    "`{}` has hashes after the end of the recording `{recording}`: they are not \
                     the hashes of a replay of it",
                    self.file
                ),
                vec![diagnostic],
            ));
        }
        let Some((end, (_, line))) = self.hashes.last_key_value() else {
            return Ok(());
        };
        if ticks == 0 || end.0 == last {
            return Ok(());
        }
        let diagnostic = Diagnostic::error(format!(
            "the hashes end at tick {}, the recording `{recording}` at tick {last}: a run that \
             completed writes the hash of its last tick",
            end.0
        ))
        .in_file(&self.file)
        .at(*line, 1)
        .field("tick")
        .expected(format!("a last line for tick {last}"))
        .found(end.0.to_string());
        Err(Failure::validation(
            format!(
                "`{}` ends at tick {}, before the end of the recording `{recording}` (tick \
                 {last}): the hashes of a run that stopped early, or of a shorter one, cannot \
                 check the whole replay",
                self.file, end.0
            ),
            vec![diagnostic],
        ))
    }
}

/// `line`, cut to 80 characters for a diagnostic.
fn shorten(line: &str) -> String {
    let mut short: String = line.chars().take(80).collect();
    if short.len() < line.len() {
        short.push_str("...");
    }
    short
}

#[cfg(test)]
mod tests {
    use ferro_core::{Hash64, Tick};

    use super::Reference;
    use crate::output::Exit;

    const TWO: &str = "{\"tick\":0,\"hash\":\"00000000000000aa\"}\n\
                       {\"tick\":3,\"hash\":\"00000000000000bb\"}\n";

    #[test]
    fn hashes_are_read_by_tick() {
        let reference = Reference::parse(TWO, "out/hashes.jsonl").expect("valid");
        assert_eq!(reference.at(Tick(0)), Some(Hash64(0xaa)));
        assert_eq!(reference.at(Tick(1)), None, "not hashed");
        assert_eq!(reference.at(Tick(3)), Some(Hash64(0xbb)));
        assert_eq!(reference.count(), 2);
    }

    #[test]
    fn a_reference_is_a_whole_run_of_the_replay() {
        let reference = Reference::parse(TWO, "out/hashes.jsonl").expect("valid");
        // Ticks 0 to 3 with the last one: a whole run of 4 ticks (`--hash-every 3`).
        assert!(reference.fits(4, "a.input.ron").is_ok());

        let longer = reference
            .fits(3, "a.input.ron")
            .expect_err("tick 3 is not replayed");
        assert_eq!((longer.exit, longer.kind), (Exit::UserError, "validation"));
        assert_eq!(
            longer.diagnostics[0].to_string(),
            "out/hashes.jsonl:2:1: error: tick 3 is after the end of the recording \
             `a.input.ron` (3 ticks, 0 to 2) (field `tick`, expected a tick of the replay, at \
             most 2, found 3)"
        );

        // The hashes of a run that stopped at tick 3 of 10 check only a part of the replay.
        let shorter = reference
            .fits(10, "a.input.ron")
            .expect_err("ticks 4 to 9 are not in the reference");
        assert_eq!(
            (shorter.exit, shorter.kind),
            (Exit::UserError, "validation")
        );
        assert_eq!(
            shorter.message,
            "`out/hashes.jsonl` ends at tick 3, before the end of the recording `a.input.ron` \
             (tick 9): the hashes of a run that stopped early, or of a shorter one, cannot check \
             the whole replay"
        );
        assert_eq!(
            shorter.diagnostics[0].to_string(),
            "out/hashes.jsonl:2:1: error: the hashes end at tick 3, the recording `a.input.ron` \
             at tick 9: a run that completed writes the hash of its last tick (field `tick`, \
             expected a last line for tick 9, found 3)"
        );
    }

    #[test]
    fn bad_lines_are_diagnostics_with_their_line() {
        let text = "\u{feff}{\"tick\":0,\"hash\":\"00000000000000aa\"}\n\
                    not json\n\
                    {\"tick\":0,\"hash\":\"00000000000000bb\"}\n\
                    {\"tick\":5,\"hash\":\"xyz\"}\n\
                    \n";
        let failure = Reference::parse(text, "ref/hashes.jsonl").expect_err("broken");
        assert_eq!(failure.kind, "validation");
        let lines: Vec<Option<u32>> = failure.diagnostics.iter().map(|d| d.line).collect();
        assert_eq!(lines, [Some(2), Some(3), Some(4)]);
        assert!(
            failure.diagnostics[1]
                .message
                .starts_with("tick 0 comes after tick 0"),
            "{}",
            failure.diagnostics[1]
        );
        assert_eq!(
            failure.message,
            "cannot read the hashes to check against, `ref/hashes.jsonl`: 3 errors"
        );
        let empty = Reference::parse("\n", "ref/hashes.jsonl").expect_err("nothing to compare");
        assert_eq!(empty.diagnostics.len(), 1);
    }
}
