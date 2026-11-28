//! The state hashes of a previous run (`hashes.jsonl`, ADR-0014) that `ferro replay --check`
//! compares tick by tick (ADR-0121).

use std::collections::BTreeMap;
use std::path::Path;

use ferro_app::TickHash;
use ferro_core::{Diagnostic, Hash64, Tick};
use serde::Serialize;

use crate::output::Failure;

/// The shape of one line, for diagnostics.
const LINE_FORMAT: &str = r#"{"tick":N,"hash":"<16 hexadecimal digits>"}"#;

/// The per-tick hashes of a previous run, by tick.
#[derive(Debug, Clone, PartialEq)]
pub struct Reference {
    /// The file, as given on the command line.
    pub file: String,
    hashes: BTreeMap<Tick, Hash64>,
}

impl Reference {
    /// Reads `path`: one `{"tick":N,"hash":"..."}` line per hashed tick, ticks increasing.
    ///
    /// # Errors
    ///
    /// `not_found` for a missing file, `io` for an unreadable one, `validation` with one
    /// diagnostic per bad line (file, line, expected, found), and for a file without hashes.
    pub fn read(path: &Path) -> Result<Self, Failure> {
        let file = path.display().to_string();
        if !path.exists() {
            return Err(Failure::not_found(format!(
                "the hashes to check against, `{file}`, do not exist: give the hashes.jsonl of \
                 a previous run (`ferro replay` or `ferro sim` with --out)"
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
            if last.is_some_and(|last| entry.tick <= last) {
                let previous = last.map_or(0, |tick| tick.0);
                problems.push(at(Diagnostic::error(format!(
                    "tick {} comes after tick {previous}: the ticks of a hashes.jsonl increase",
                    entry.tick.0
                ))
                .field("tick")
                .expected(format!("a tick after {previous}"))
                .found(entry.tick.0.to_string())));
                continue;
            }
            last = Some(entry.tick);
            hashes.insert(entry.tick, entry.hash);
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
        self.hashes.get(&tick).copied()
    }

    /// The first and the last tick with a hash.
    pub fn span(&self) -> (Tick, Tick) {
        let first = self.hashes.keys().next().copied().unwrap_or_default();
        let last = self.hashes.keys().next_back().copied().unwrap_or_default();
        (first, last)
    }

    /// Checks that a replay of `ticks` ticks (ticks 0 to `ticks` - 1) reaches every tick of the
    /// reference.
    ///
    /// # Errors
    ///
    /// A `usage` failure naming the `--ticks` that would.
    pub fn fits(&self, ticks: u64) -> Result<(), Failure> {
        let (_, last) = self.span();
        if last.0 < ticks {
            return Ok(());
        }
        Err(Failure::usage(format!(
            "`{}` has hashes up to tick {} but the replay runs {ticks} ticks (0 to {}): replay \
             at least {} ticks with --ticks {}",
            self.file,
            last.0,
            ticks.saturating_sub(1),
            last.0 + 1,
            last.0 + 1
        )))
    }
}

/// What a comparison found so far.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub struct Comparison {
    /// Ticks compared and found identical.
    pub compared: u64,
    /// The first tick compared.
    pub first_tick: Option<Tick>,
    /// The last tick compared.
    pub last_tick: Option<Tick>,
}

impl Comparison {
    /// Records an identical tick.
    pub fn identical(&mut self, tick: Tick) {
        self.compared += 1;
        self.first_tick.get_or_insert(tick);
        self.last_tick = Some(tick);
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

    use super::{Comparison, Reference};
    use crate::output::Exit;

    const TWO: &str = "{\"tick\":0,\"hash\":\"00000000000000aa\"}\n\
                       {\"tick\":3,\"hash\":\"00000000000000bb\"}\n";

    #[test]
    fn hashes_are_read_by_tick() {
        let reference = Reference::parse(TWO, "out/hashes.jsonl").expect("valid");
        assert_eq!(reference.at(Tick(0)), Some(Hash64(0xaa)));
        assert_eq!(reference.at(Tick(1)), None, "not hashed");
        assert_eq!(reference.at(Tick(3)), Some(Hash64(0xbb)));
        assert_eq!(reference.span(), (Tick(0), Tick(3)));
        assert!(reference.fits(4).is_ok());
        let short = reference.fits(3).expect_err("tick 3 is not replayed");
        assert_eq!(short.exit, Exit::UserError);
        assert_eq!(
            short.message,
            "`out/hashes.jsonl` has hashes up to tick 3 but the replay runs 3 ticks (0 to 2): \
             replay at least 4 ticks with --ticks 4"
        );
    }

    #[test]
    fn bad_lines_are_diagnostics_with_their_line() {
        let text = "{\"tick\":0,\"hash\":\"00000000000000aa\"}\n\
                    not json\n\
                    {\"tick\":0,\"hash\":\"00000000000000bb\"}\n\
                    {\"tick\":5,\"hash\":\"xyz\"}\n";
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
        let empty = Reference::parse("\n", "ref/hashes.jsonl").expect_err("nothing to compare");
        assert_eq!(empty.diagnostics.len(), 1);
    }

    #[test]
    fn a_comparison_counts_the_identical_ticks() {
        let mut comparison = Comparison::default();
        comparison.identical(Tick(4));
        comparison.identical(Tick(5));
        assert_eq!(
            comparison,
            Comparison {
                compared: 2,
                first_tick: Some(Tick(4)),
                last_tick: Some(Tick(5)),
            }
        );
    }
}
