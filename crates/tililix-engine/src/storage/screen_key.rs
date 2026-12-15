//! The shared name of the two screens.

/// Names one of the two screens of a terminal; storage's `ScreenSet` is indexed by it.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum ScreenKey {
    /// The main screen, the one with scrollback.
    Primary,
    /// The alternate screen (modes 47, 1047, 1049).
    Alternate,
}

#[cfg(test)]
mod tests {
    use super::ScreenKey;

    #[test]
    fn the_two_screens_are_distinct_and_copyable() {
        let key = ScreenKey::Primary;
        let copy = key;
        assert_eq!(key, copy);
        assert_ne!(ScreenKey::Primary, ScreenKey::Alternate);
    }
}
