//! The registration of a new game in the CLI (ADR-0161): a deterministic text edit between two
//! marker lines, one line per game sorted by name, the rest of the file untouched.

use ferro_core::Diagnostic;

/// The marker comments, after the comment sign of the file (`#` or `//`).
const BEGIN: &str = "ferro-new: games begin";
const END: &str = "ferro-new: games end";

/// A file of the CLI and the line that registers a game in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Insertion {
    /// The file, relative to the workspace root (for messages).
    pub file: &'static str,
    /// The comment sign of the file: `#` or `//`.
    pub comment: &'static str,
    /// The line to add, without indentation (`demo = { path = "../../games/demo" }`).
    pub line: String,
}

/// The edited text and where the line went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edited {
    /// The whole new text of the file.
    pub text: String,
    /// The 1-based line number of the added line.
    pub line_number: usize,
    /// The added line as written (with its indentation).
    pub line: String,
}

impl Insertion {
    /// Adds the line of `name` to the block between the markers of `text`, before the first
    /// line of a game whose name sorts after `name` (otherwise before the end marker), with the
    /// indentation of the begin marker and the line ending of the file.
    pub fn apply(&self, text: &str, name: &str) -> Result<Edited, Diagnostic> {
        let begin = format!("{} {BEGIN}", self.comment);
        let end = format!("{} {END}", self.comment);
        let lines: Vec<&str> = text.split_inclusive('\n').collect();
        let find = |marker: &str| -> Result<usize, Diagnostic> {
            let found: Vec<usize> = lines
                .iter()
                .enumerate()
                .filter(|(_, line)| line.trim() == marker)
                .map(|(index, _)| index)
                .collect();
            match found.as_slice() {
                [index] => Ok(*index),
                [] => Err(self.problem(
                    None,
                    format!("the marker line `{marker}` is missing"),
                    format!("one line `{marker}` around the linked games"),
                    "no such line".to_owned(),
                )),
                [_, second, ..] => Err(self.problem(
                    Some(*second),
                    format!("the marker line `{marker}` appears {} times", found.len()),
                    "exactly one".to_owned(),
                    format!("{} lines", found.len()),
                )),
            }
        };
        let first = find(&begin)?;
        let last = find(&end)?;
        if last < first {
            return Err(self.problem(
                Some(last),
                format!("the marker line `{end}` comes before `{begin}`"),
                format!("`{begin}`, the games, then `{end}`"),
                "the end marker first".to_owned(),
            ));
        }
        let entries = &lines[first + 1..last];
        if let Some(index) = entries
            .iter()
            .position(|line| entry_name(line) == Some(name))
        {
            return Err(self.problem(
                Some(first + 1 + index),
                format!("the game `{name}` is already registered"),
                "a game that is not linked yet".to_owned(),
                format!("`{}`", entries[index].trim()),
            ));
        }
        let after = entries
            .iter()
            .position(|line| entry_name(line).is_some_and(|other| other > name))
            .unwrap_or(entries.len());
        let at = first + 1 + after;
        let indent: String = lines[first]
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .collect();
        let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
        let added = format!("{indent}{}", self.line);
        let mut out = String::with_capacity(text.len() + added.len() + newline.len());
        for line in &lines[..at] {
            out.push_str(line);
        }
        out.push_str(&added);
        out.push_str(newline);
        for line in &lines[at..] {
            out.push_str(line);
        }
        Ok(Edited {
            text: out,
            line_number: at + 1,
            line: added,
        })
    }

    /// A diagnostic about the file at the 0-based line `index`.
    fn problem(
        &self,
        index: Option<usize>,
        message: String,
        expected: String,
        found: String,
    ) -> Diagnostic {
        let diagnostic = Diagnostic::error(message)
            .in_file(self.file)
            .expected(expected)
            .found(found);
        match index.and_then(|index| u32::try_from(index + 1).ok()) {
            Some(line) => diagnostic.at(line, 1),
            None => diagnostic,
        }
    }
}

/// The game a line of the block registers: its leading `[a-z0-9_]` word.
fn entry_name(line: &str) -> Option<&str> {
    let trimmed = line.trim_start();
    let end = trimmed
        .find(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'))
        .unwrap_or(trimmed.len());
    (end > 0).then(|| &trimmed[..end])
}

#[cfg(test)]
mod tests {
    use super::Insertion;

    fn manifest(line: String) -> Insertion {
        Insertion {
            file: "crates/ferro_cli/Cargo.toml",
            comment: "#",
            line,
        }
    }

    fn games(name: &str) -> Insertion {
        Insertion {
            file: "crates/ferro_cli/src/games.rs",
            comment: "//",
            line: format!("{name}::GAME,"),
        }
    }

    const MANIFEST: &str = "[dependencies]\n# The games.\n# ferro-new: games begin\n\
                            angle_trainer = { path = \"../../games/angle_trainer\" }\n\
                            zeta = { path = \"../../games/zeta\" }\n\
                            # ferro-new: games end\nclap.workspace = true\n";

    const GAMES: &str = "pub const GAMES: &[Game] = &[\n    // ferro-new: games begin\n    \
                         angle_trainer::GAME,\n    // ferro-new: games end\n];\n";

    #[test]
    fn the_line_goes_in_name_order_and_nothing_else_changes() {
        let line = |name: &str| format!("{name} = {{ path = \"../../games/{name}\" }}");
        let edited = manifest(line("demo"))
            .apply(MANIFEST, "demo")
            .expect("inserted");
        assert_eq!(edited.line_number, 5);
        assert_eq!(
            edited.text,
            MANIFEST.replace("zeta =", "demo = { path = \"../../games/demo\" }\nzeta =")
        );
        let first = manifest(line("aardvark"))
            .apply(MANIFEST, "aardvark")
            .expect("inserted");
        assert_eq!(first.line_number, 4, "before angle_trainer");
        let last = manifest(line("zz"))
            .apply(MANIFEST, "zz")
            .expect("inserted");
        assert_eq!(last.line_number, 6, "before the end marker");
        // A prefix sorts first: `angle` before `angle_trainer`.
        let prefix = manifest(line("angle"))
            .apply(MANIFEST, "angle")
            .expect("ok");
        assert_eq!(prefix.line_number, 4);
    }

    #[test]
    fn the_indentation_and_line_ending_of_the_file_are_kept() {
        let edited = games("demo").apply(GAMES, "demo").expect("inserted");
        assert_eq!(edited.line, "    demo::GAME,");
        assert_eq!(
            edited.text,
            "pub const GAMES: &[Game] = &[\n    // ferro-new: games begin\n    \
             angle_trainer::GAME,\n    demo::GAME,\n    // ferro-new: games end\n];\n"
        );
        let crlf = GAMES.replace('\n', "\r\n");
        let edited = games("demo").apply(&crlf, "demo").expect("inserted");
        assert_eq!(
            edited.text,
            edited.text.replace("\r\n", "\n").replace('\n', "\r\n")
        );
        assert!(edited.text.contains("    demo::GAME,\r\n"));
    }

    #[test]
    fn missing_doubled_or_swapped_markers_and_known_games_are_refused() {
        let missing = games("demo")
            .apply("pub const GAMES: &[Game] = &[];\n", "demo")
            .expect_err("no markers");
        assert_eq!(
            missing.message,
            "the marker line `// ferro-new: games begin` is missing"
        );
        assert_eq!(
            missing.file.as_deref(),
            Some("crates/ferro_cli/src/games.rs")
        );
        let doubled = format!("{GAMES}// ferro-new: games end\n");
        let error = games("demo").apply(&doubled, "demo").expect_err("two ends");
        assert_eq!(error.line, Some(6));
        assert!(
            error.message.contains("appears 2 times"),
            "{}",
            error.message
        );
        let swapped = "// ferro-new: games end\n// ferro-new: games begin\n";
        let error = games("demo").apply(swapped, "demo").expect_err("swapped");
        assert!(error.message.contains("comes before"), "{}", error.message);
        let known = games("angle_trainer")
            .apply(GAMES, "angle_trainer")
            .expect_err("already there");
        assert_eq!(
            known.message,
            "the game `angle_trainer` is already registered"
        );
        assert_eq!(known.line, Some(3));
        // Written in another way, the game is still known.
        let other = "# ferro-new: games begin\nzeta = { path = \"../zeta\", features = [] }\n\
                     # ferro-new: games end\n";
        let line = "zeta = { path = \"../../games/zeta\" }".to_owned();
        let known = manifest(line).apply(other, "zeta").expect_err("known");
        assert_eq!(known.line, Some(2));
        assert_eq!(
            known.found.as_deref(),
            Some("`zeta = { path = \"../zeta\", features = [] }`")
        );
    }
}
