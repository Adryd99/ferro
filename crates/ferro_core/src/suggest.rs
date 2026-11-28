//! "Did you mean ...?" suggestions for mistyped names (design principle 6): component names,
//! fields, files, entities.

/// The candidate closest to `name`, if it is close enough to be a likely typo: at most one
/// edit for names up to four characters, two for longer ones. The distance ignores ASCII letter
/// case and counts insertions, deletions, substitutions and swaps of two adjacent characters
/// (`Fier` → `Fire`). An exact match is not a suggestion. Ties go to the earliest candidate,
/// so the answer does not depend on anything but the order of `candidates`.
///
/// ```
/// let components = ["BotBrain", "Health", "MeshRenderer"];
/// assert_eq!(ferro_core::suggest("BotBrian", components), Some("BotBrain"));
/// assert_eq!(ferro_core::suggest("Weapon", components), None);
/// ```
pub fn suggest<'a>(name: &str, candidates: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let target: Vec<char> = name.to_ascii_lowercase().chars().collect();
    let limit = if target.len() <= 4 { 1 } else { 2 };
    let mut best: Option<(usize, &'a str)> = None;
    for candidate in candidates {
        if candidate == name {
            continue;
        }
        let other: Vec<char> = candidate.to_ascii_lowercase().chars().collect();
        let distance = edit_distance(&target, &other);
        if distance <= limit && best.is_none_or(|(kept, _)| distance < kept) {
            best = Some((distance, candidate));
        }
    }
    best.map(|(_, candidate)| candidate)
}

/// Optimal string alignment distance: insertions, deletions, substitutions and swaps of two
/// adjacent characters each cost one.
fn edit_distance(a: &[char], b: &[char]) -> usize {
    // Three rows of the dynamic-programming table: i - 2, i - 1 and i.
    let mut before: Vec<usize> = vec![0; b.len() + 1];
    let mut previous: Vec<usize> = (0..=b.len()).collect();
    let mut current: Vec<usize> = vec![0; b.len() + 1];
    for i in 1..=a.len() {
        current[0] = i;
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut best = (previous[j - 1] + cost)
                .min(previous[j] + 1)
                .min(current[j - 1] + 1);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                best = best.min(before[j - 2] + 1);
            }
            current[j] = best;
        }
        std::mem::swap(&mut before, &mut previous);
        std::mem::swap(&mut previous, &mut current);
    }
    previous[b.len()]
}

#[cfg(test)]
mod tests {
    use super::{edit_distance, suggest};

    fn distance(a: &str, b: &str) -> usize {
        let a: Vec<char> = a.chars().collect();
        let b: Vec<char> = b.chars().collect();
        edit_distance(&a, &b)
    }

    #[test]
    fn distances_count_edits_and_adjacent_swaps() {
        assert_eq!(distance("fire", "fire"), 0);
        assert_eq!(distance("fier", "fire"), 1, "adjacent swap");
        assert_eq!(distance("look", "lok"), 1);
        assert_eq!(distance("kitten", "sitting"), 3);
        assert_eq!(distance("", "abc"), 3);
        assert_eq!(distance("abc", ""), 3);
        assert_eq!(distance("ü", "u"), 1, "characters, not bytes");
    }

    #[test]
    fn picks_the_closest_likely_typo() {
        let names = ["Health", "BotBrain", "MeshRenderer", "Hitboxes"];
        assert_eq!(suggest("BotBrian", names), Some("BotBrain"));
        assert_eq!(
            suggest("health", names),
            Some("Health"),
            "letter case is free"
        );
        assert_eq!(suggest("MeshRendrer", names), Some("MeshRenderer"));
        assert_eq!(suggest("Weapon", names), None, "too far from everything");
        assert_eq!(
            suggest("Health", names),
            None,
            "an exact match is no suggestion"
        );
        assert_eq!(
            suggest("max", ["mx", "may"]),
            Some("mx"),
            "first of equal ties"
        );
        assert_eq!(suggest("ab", ["xy"]), None, "short names allow one edit");
        assert_eq!(suggest("x", std::iter::empty()), None);
    }
}
