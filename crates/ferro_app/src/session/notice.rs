//! Problems a session shows on screen until they are solved (ADR-0112): a file that no longer
//! loads, a scene that cannot be rebuilt, entities the extract leaves out, a recording that
//! stopped. Every new or changed problem also goes to the log, once.

use std::collections::BTreeMap;

/// Lines of the panel at most; the rest is summarized.
pub const MAX_LINES: usize = 12;

/// Characters of a line of the panel at most: a longer line wraps at its last space before
/// them (the panel's text, 20 reference pixels high, fits about 180 across 1920).
pub const WRAP_COLUMNS: usize = 150;

/// The indentation of the lines a long line wraps into.
const WRAP_INDENT: &str = "    ";

/// One problem: a title and its details (diagnostics with file, line and field).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    /// What is wrong, in one line.
    pub title: String,
    /// The details, one per line.
    pub lines: Vec<String>,
}

/// The problems on screen, by key (`reload:materials/x.ron`, `extract`, `recording`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Notices {
    entries: BTreeMap<String, Notice>,
}

impl Notices {
    /// Shows `notice` under `key`, replacing the previous one; true if it is new or different
    /// (the caller logs it then).
    pub fn set(&mut self, key: impl Into<String>, notice: Notice) -> bool {
        let key = key.into();
        if self.entries.get(&key) == Some(&notice) {
            return false;
        }
        tracing::warn!(
            "{}{}",
            notice.title,
            notice
                .lines
                .iter()
                .map(|line| format!("\n  {line}"))
                .collect::<String>()
        );
        self.entries.insert(key, notice);
        true
    }

    /// Removes the problem `key` (it was solved); true if there was one.
    pub fn clear(&mut self, key: &str) -> bool {
        let removed = self.entries.remove(key).is_some();
        if removed {
            tracing::info!(problem = key, "solved");
        }
        removed
    }

    /// Whether the problem `key` is shown.
    pub fn contains(&self, key: &str) -> bool {
        self.entries.contains_key(key)
    }

    /// Whether nothing is shown.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The keys of the problems shown, sorted.
    pub fn keys(&self) -> Vec<&str> {
        self.entries.keys().map(String::as_str).collect()
    }

    /// The text of the panel: every title with its indented details, lines longer than
    /// [`WRAP_COLUMNS`] wrapped, at most [`MAX_LINES`] lines, then how many more lines there
    /// are.
    pub fn text(&self) -> String {
        let lines: Vec<String> = self
            .entries
            .values()
            .flat_map(|notice| {
                std::iter::once(notice.title.clone())
                    .chain(notice.lines.iter().map(|line| format!("  {line}")))
            })
            .flat_map(|line| wrap(&line))
            .collect();
        if lines.len() <= MAX_LINES {
            return lines.join("\n");
        }
        let hidden = lines.len() - (MAX_LINES - 1);
        let mut shown = lines[..MAX_LINES - 1].to_vec();
        shown.push(format!("... and {hidden} more lines in the log"));
        shown.join("\n")
    }
}

/// `line` (and every line inside it) cut into lines of at most [`WRAP_COLUMNS`] characters, at
/// the last space before the limit (anywhere, without one); the lines after the first are
/// indented with [`WRAP_INDENT`].
fn wrap(line: &str) -> Vec<String> {
    let mut wrapped = Vec::new();
    for part in line.split('\n') {
        let mut rest = part;
        let mut first = true;
        loop {
            let indent = if first { "" } else { WRAP_INDENT };
            let room = WRAP_COLUMNS - indent.len();
            let Some((limit, _)) = rest.char_indices().nth(room) else {
                wrapped.push(format!("{indent}{rest}"));
                break;
            };
            // The last space that leaves some text before it (not a detail's leading indent).
            let cut = rest[..limit]
                .rfind(' ')
                .filter(|&at| !rest[..at].trim().is_empty())
                .unwrap_or(limit);
            wrapped.push(format!("{indent}{}", &rest[..cut]));
            rest = rest[cut..].trim_start_matches(' ');
            first = false;
            if rest.is_empty() {
                break;
            }
        }
    }
    wrapped
}

#[cfg(test)]
mod tests {
    use super::{MAX_LINES, Notice, Notices, WRAP_COLUMNS};

    fn notice(title: &str, lines: &[&str]) -> Notice {
        Notice {
            title: title.to_owned(),
            lines: lines.iter().map(|line| (*line).to_owned()).collect(),
        }
    }

    #[test]
    fn notices_stay_until_cleared_and_are_logged_when_they_change() {
        let mut notices = Notices::default();
        assert!(notices.is_empty() && notices.text().is_empty());
        let broken = notice(
            "materials/bot_red.ron no longer loads; the last good version stays",
            &["materials/bot_red.ron:3:12: error: unknown field `albdo`"],
        );
        assert!(notices.set("reload:materials/bot_red.ron", broken.clone()));
        assert!(
            !notices.set("reload:materials/bot_red.ron", broken),
            "same text"
        );
        assert!(notices.set("extract", notice("1 entity is not drawn", &[])));
        assert_eq!(notices.keys(), ["extract", "reload:materials/bot_red.ron"]);
        assert_eq!(
            notices.text(),
            "1 entity is not drawn\nmaterials/bot_red.ron no longer loads; the last good \
             version stays\n  materials/bot_red.ron:3:12: error: unknown field `albdo`"
        );
        assert!(notices.clear("extract"));
        assert!(!notices.clear("extract"));
        assert!(notices.contains("reload:materials/bot_red.ron"));
    }

    #[test]
    fn long_lines_wrap_at_a_space() {
        let mut notices = Notices::default();
        let words = "word ".repeat(40); // 200 characters
        let path = format!("C:/{}", "x".repeat(200));
        notices.set("long", notice(words.trim_end(), &[path.as_str(), "short"]));
        let text = notices.text();
        let lines: Vec<&str> = text.lines().collect();
        assert!(
            lines
                .iter()
                .all(|line| line.chars().count() <= WRAP_COLUMNS),
            "{lines:#?}"
        );
        assert_eq!(
            lines[0],
            "word ".repeat(30).trim_end(),
            "cut at the last space"
        );
        assert_eq!(lines[1], format!("    {}", "word ".repeat(10).trim_end()));
        assert!(lines[2].starts_with("  C:/xxx"), "a detail without spaces");
        assert_eq!(lines[2].chars().count(), WRAP_COLUMNS, "cut anywhere");
        assert!(lines[3].starts_with("    xxx"), "{}", lines[3]);
        assert_eq!(*lines.last().expect("lines"), "  short");
        // Every character is still there, in order.
        let joined: String = lines.concat().chars().filter(|c| *c != ' ').collect();
        let expected: String = format!("{words}{path}short")
            .chars()
            .filter(|c| *c != ' ')
            .collect();
        assert_eq!(joined, expected);
    }

    #[test]
    fn a_long_panel_is_cut() {
        let mut notices = Notices::default();
        let lines: Vec<String> = (0..20).map(|line| format!("problem {line}")).collect();
        let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        notices.set("scene", notice("the scene cannot be rebuilt", &refs));
        let text = notices.text();
        assert_eq!(text.lines().count(), MAX_LINES);
        assert!(text.ends_with("... and 10 more lines in the log"), "{text}");
    }
}
