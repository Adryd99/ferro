//! The state hashes of a previous run (`hashes.jsonl`, ADR-0014) that `ferro replay --check`
//! compares tick by tick (ADR-0122).

use std::collections::BTreeMap;
use std::path::Path;

use ferro_app::TickHash;
use ferro_core::{Diagnostic, Hash64, Tick};

use crate::output::Failure;

/// The shape of one line, for diagnostics.
const LINE_FORMAT: &str = r#"{"tick":N,"hash":"<16 hexadecimal digits>"}"#;

/// The per-tick hashes of a previous run, by tick, with the line of each.
#[derive(Debug, Clone, PartialEq)]
pub struct Reference {
    /// The file, as given on the command line.
    pub file: String,
    hashes: BTreeMap<Tick, (Hash64, u32)>,
}

impl Reference {
    /// Reads `path`: one `{"tick":N,"hash":"..."}` line per hashed tick, ticks increasing.
    ///
    /// # Errors
    ///
    /// `not_found` for a missing file, `usage` for a folder, `io` for an unreadable file,
    /// `validation` with one diagnostic per bad line (file, line, expected, found), and for a
    /// file without hashes.
    pub fn read(path: &Path) -> Result<Self, Failure> {
        let file = path.display().to_string().replace('\\', "/");
        if path.is_dir() {
            return Err(Failure::usage(format!(
                "`{file}` is a folder: give the hashes.jsonl of the run (`{file}/hashes.jsonl`)"
            )));
        }
        if !path.is_file() {
            return Err(Failure::not_found(format!(
                "the hashes to check against, `{file}`, do not exist: give the hashes.jsonl of \
                 a previous run (`ferro replay --hash-every 1 --out DIR`, or `ferro sim --input`)"
            )));
        }
        let text = std::fs::read_to_string(path)
            .map_err(|error| Failure::io(format!("cannot read `{file}`: {error}")))?;
        Self::parse(&text, &file)
    }

    /// Parses the text of a `hashes.jsonl` named `file`.
    ///
    /// # Errors
    ///
    /// As [`Reference::read`].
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

    /// Checks that a replay of `recording`, `ticks` ticks long (ticks 0 to `ticks` - 1), reaches
    /// every tick of the reference: hashes of later ticks are not of a replay of this recording.
    ///
    /// # Errors
    ///
    /// A `validation` failure at the line of the first tick beyond the replay.
    pub fn within(&self, ticks: u64, recording: &str) -> Result<(), Failure> {
        let Some((tick, (_, line))) = self.hashes.range(Tick(ticks)..).next() else {
            return Ok(());
        };
        let last = ticks.saturating_sub(1);
        let diagnostic = Diagnostic::error(format!(
            "tick {} is after the end of the recording `{recording}` ({ticks} ticks, 0 to {last})",
            tick.0
        ))
        .in_file(&self.file)
        .at(*line, 1)
        .field("tick")
        .expected(format!("a tick of the replay, at most {last}"))
        .found(tick.0.to_string());
        Err(Failure::validation(
            format!(
                "`{}` has hashes after the end of the recording `{recording}`: they are not the \
                 hashes of a replay of it",
                self.file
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
        assert!(reference.within(4, "a.input.ron").is_ok());
        let short = reference
            .within(3, "a.input.ron")
            .expect_err("tick 3 is not replayed");
        assert_eq!((short.exit, short.kind), (Exit::UserError, "validation"));
        assert_eq!(
            short.diagnostics[0].to_string(),
            "out/hashes.jsonl:2:1: error: tick 3 is after the end of the recording \
             `a.input.ron` (3 ticks, 0 to 2) (field `tick`, expected a tick of the replay, at \
             most 2, found 3)"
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
