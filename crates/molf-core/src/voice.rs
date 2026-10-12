//! Whose daemon hears a dictation (D203), the same rule on the window and
//! the phone.

/// Whose daemon turns a dictation into text (D203): the computer chosen
/// under Runs on (D214), when it hears; without a choice, `near` — the
/// session's own computer — when it hears, else the first of `all` that
/// does. A chosen computer that does not hear, or is not among the
/// client's, is nobody: the person picked it, and speech is not sent
/// somewhere else behind their back. `None`: the microphone is not offered.
pub fn hearer<K: PartialEq>(
    chosen: Option<K>,
    near: Option<K>,
    all: impl IntoIterator<Item = K>,
    hears: impl Fn(&K) -> bool,
) -> Option<K> {
    if let Some(chosen) = chosen {
        return hears(&chosen).then_some(chosen);
    }
    near.filter(&hears).or_else(|| all.into_iter().find(|k| hears(k)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// D203: the choice wins or nobody; without one, the session's own
    /// computer, then the first that hears.
    #[test]
    fn who_hears_a_dictation() {
        let hears = |k: &&str| ["b", "c"].contains(k);
        assert_eq!(hearer(Some("c"), Some("b"), ["a", "b", "c"], hears), Some("c"));
        assert_eq!(hearer(Some("a"), Some("b"), ["a", "b", "c"], hears), None, "chosen, and deaf");
        assert_eq!(hearer(None, Some("c"), ["a", "b", "c"], hears), Some("c"));
        assert_eq!(hearer(None, Some("a"), ["a", "b", "c"], hears), Some("b"));
        assert_eq!(hearer(None, None, ["a"], hears), None);
    }
}
