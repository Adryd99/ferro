//! "Did you mean ...?" suggestions for mistyped names.

/// The candidate closest to `name` (case-insensitive edit distance), if it is close enough to
/// be a likely typo: at most one edit for names up to four characters, two for longer ones.
/// Ties go to the earliest candidate, so the answer is deterministic.
pub(crate) fn closest<'a>(
    name: &str,
    candidates: impl IntoIterator<Item = &'a str>,
) -> Option<&'a str> {
    let target: Vec<char> = name.to_ascii_lowercase().chars().collect();
    let limit = if target.len() <= 4 { 1 } else { 2 };
    let mut best: Option<(usize, &'a str)> = None;
    for candidate in candidates {
        let other: Vec<char> = candidate.to_ascii_lowercase().chars().collect();
        let distance = edit_distance(&target, &other);
        if distance <= limit && best.is_none_or(|(d, _)| distance < d) {
            best = Some((distance, candidate));
        }
    }
    best.map(|(_, candidate)| candidate)
}

/// Edit distance where an insertion, a deletion, a substitution or a swap of two adjacent
/// characters each cost one (optimal string alignment).
fn edit_distance(a: &[char], b: &[char]) -> usize {
    // Three rows of the dynamic-programming table: i-2, i-1 and i.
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
    use super::{closest, edit_distance};

    fn distance(a: &str, b: &str) -> usize {
        let a: Vec<char> = a.chars().collect();
        let b: Vec<char> = b.chars().collect();
        edit_distance(&a, &b)
    }

    #[test]
    fn distances() {
        assert_eq!(distance("fire", "fire"), 0);
        assert_eq!(distance("fier", "fire"), 1, "adjacent swap");
        assert_eq!(distance("look", "lok"), 1);
        assert_eq!(distance("kitten", "sitting"), 3);
        assert_eq!(distance("", "abc"), 3);
        assert_eq!(distance("abc", ""), 3);
    }

    #[test]
    fn picks_the_closest_likely_typo() {
        let actions = ["Fire", "Jump", "MoveForward", "MoveRight"];
        assert_eq!(closest("Fier", actions), Some("Fire"));
        assert_eq!(closest("fire", actions), Some("Fire"), "case-insensitive");
        assert_eq!(closest("moveforwrd", actions), Some("MoveForward"));
        assert_eq!(closest("MoveRigth", actions), Some("MoveRight"));
        assert_eq!(closest("Crouch", actions), None);
        assert_eq!(closest("Jmp", actions), Some("Jump"));
        assert_eq!(closest("Jp", actions), None, "short names allow one edit");
    }
}
