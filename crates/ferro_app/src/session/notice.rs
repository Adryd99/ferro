//! Problems a session shows on screen until they are solved (ADR-0112): a file that no longer
//! loads, a scene that cannot be rebuilt, entities the extract leaves out, a recording that
//! stopped. Every new or changed problem also goes to the log, once.

use std::collections::BTreeMap;

/// Lines of the panel at most; the rest is summarized.
pub const MAX_LINES: usize = 12;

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

    /// The text of the panel: every title with its indented details, at most [`MAX_LINES`]
    /// lines, then how many more lines there are.
    pub fn text(&self) -> String {
        let lines: Vec<String> = self
            .entries
            .values()
            .flat_map(|notice| {
                std::iter::once(notice.title.clone())
                    .chain(notice.lines.iter().map(|line| format!("  {line}")))
            })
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

#[cfg(test)]
mod tests {
    use super::{MAX_LINES, Notice, Notices};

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
