//! The 21 machine states and the byte classes the transitions are written over.

/// A parser state. `StringEsc` is entered on ESC from any of the ten string states and remembers its parent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum State {
    Ground,
    Escape,
    EscapeIntermediate,
    CsiEntry,
    CsiParam,
    CsiIntermediate,
    CsiIgnore,
    DcsEntry,
    DcsParam,
    DcsIntermediate,
    DcsSmall,
    DcsIgnore,
    OscNumber,
    OscSmall,
    OscStream,
    OscSkip,
    ApcFirst,
    ApcStream,
    ApcSkip,
    SosPmSkip,
    StringEsc,
}

/// What a string state does with its payload.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Role {
    /// The kind is not decided yet (`OscNumber`, `ApcFirst`).
    Undecided,
    /// Buffered once.
    Small,
    /// Handed on as slices.
    Stream,
    /// Consumed.
    Skip,
}

impl State {
    /// Every state.
    #[cfg(any(test, kani))]
    pub(crate) const ALL: [State; 21] = [
        State::Ground,
        State::Escape,
        State::EscapeIntermediate,
        State::CsiEntry,
        State::CsiParam,
        State::CsiIntermediate,
        State::CsiIgnore,
        State::DcsEntry,
        State::DcsParam,
        State::DcsIntermediate,
        State::DcsSmall,
        State::DcsIgnore,
        State::OscNumber,
        State::OscSmall,
        State::OscStream,
        State::OscSkip,
        State::ApcFirst,
        State::ApcStream,
        State::ApcSkip,
        State::SosPmSkip,
        State::StringEsc,
    ];

    /// The ten states `StringEsc` can come from.
    #[cfg(test)]
    pub(crate) const STRINGS: [State; 10] = [
        State::DcsSmall,
        State::DcsIgnore,
        State::OscNumber,
        State::OscSmall,
        State::OscStream,
        State::OscSkip,
        State::ApcFirst,
        State::ApcStream,
        State::ApcSkip,
        State::SosPmSkip,
    ];

    /// Whether this is one of the ten string states (`StringEsc` is not).
    pub(crate) const fn is_string(self) -> bool {
        self.role().is_some()
    }

    /// The payload handling of a string state.
    pub(crate) const fn role(self) -> Option<Role> {
        match self {
            State::OscNumber | State::ApcFirst => Some(Role::Undecided),
            State::OscSmall | State::DcsSmall => Some(Role::Small),
            State::OscStream | State::ApcStream => Some(Role::Stream),
            State::OscSkip | State::DcsIgnore | State::ApcSkip | State::SosPmSkip => {
                Some(Role::Skip)
            }
            _ => None,
        }
    }
}

/// Byte classes: the finest split every state's rules need.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Class {
    /// 0x07, a terminator in OSC and a plain C0 elsewhere.
    Bel,
    /// 0x18.
    Can,
    /// 0x1A.
    Sub,
    /// 0x1B.
    Esc,
    /// Every other C0 byte.
    C0,
    /// 0x20-0x2F.
    Inter,
    /// 0x30-0x39.
    Digit,
    /// 0x3A.
    Colon,
    /// 0x3B.
    Semi,
    /// 0x3C-0x3F.
    Leader,
    /// 0x40-0x7E.
    Final,
    /// 0x7F.
    Del,
    /// 0x80-0xFF.
    High,
}

/// The class of a byte.
pub(crate) const fn classify(b: u8) -> Class {
    match b {
        0x07 => Class::Bel,
        0x18 => Class::Can,
        0x1A => Class::Sub,
        0x1B => Class::Esc,
        0x00..=0x1F => Class::C0,
        0x20..=0x2F => Class::Inter,
        0x30..=0x39 => Class::Digit,
        0x3A => Class::Colon,
        0x3B => Class::Semi,
        0x3C..=0x3F => Class::Leader,
        0x40..=0x7E => Class::Final,
        0x7F => Class::Del,
        0x80..=0xFF => Class::High,
    }
}

impl Class {
    /// Every class.
    #[cfg(test)]
    pub(crate) const ALL: [Class; 13] = [
        Class::Bel,
        Class::Can,
        Class::Sub,
        Class::Esc,
        Class::C0,
        Class::Inter,
        Class::Digit,
        Class::Colon,
        Class::Semi,
        Class::Leader,
        Class::Final,
        Class::Del,
        Class::High,
    ];

    /// Bytes that stand for the class in the exhaustive tests (first, last and one inside).
    #[cfg(test)]
    pub(crate) const fn representatives(self) -> &'static [u8] {
        match self {
            Class::Bel => &[0x07],
            Class::Can => &[0x18],
            Class::Sub => &[0x1A],
            Class::Esc => &[0x1B],
            Class::C0 => &[0x00, 0x0A, 0x1F],
            Class::Inter => &[0x20, 0x24, 0x2F],
            Class::Digit => &[0x30, 0x35, 0x39],
            Class::Colon => &[0x3A],
            Class::Semi => &[0x3B],
            Class::Leader => &[0x3C, 0x3F],
            Class::Final => &[0x40, 0x6D, 0x7E],
            Class::Del => &[0x7F],
            Class::High => &[0x80, 0x9B, 0xC3, 0xFF],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_byte_has_exactly_one_class_and_the_ranges_are_right() {
        for b in 0..=255u8 {
            let class = classify(b);
            let expected = match b {
                0x07 => Class::Bel,
                0x18 => Class::Can,
                0x1A => Class::Sub,
                0x1B => Class::Esc,
                0x00..=0x1F => Class::C0,
                0x20..=0x2F => Class::Inter,
                0x30..=0x39 => Class::Digit,
                0x3A => Class::Colon,
                0x3B => Class::Semi,
                0x3C..=0x3F => Class::Leader,
                0x40..=0x7E => Class::Final,
                0x7F => Class::Del,
                0x80..=0xFF => Class::High,
            };
            assert_eq!(class, expected, "byte {b:#04x}");
        }
    }

    #[test]
    fn there_are_twenty_one_states_and_ten_string_states() {
        assert_eq!(State::ALL.len(), 21);
        assert_eq!(State::ALL.iter().filter(|s| s.is_string()).count(), 10);
        assert_eq!(State::STRINGS.len(), 10);
        assert!(State::STRINGS.iter().all(|s| s.is_string()));
        assert!(!State::StringEsc.is_string() && !State::Ground.is_string());
    }

    #[test]
    fn roles_cover_exactly_the_string_states() {
        for s in State::ALL {
            assert_eq!(s.role().is_some(), s.is_string(), "{s:?}");
        }
        assert_eq!(State::OscNumber.role(), Some(Role::Undecided));
        assert_eq!(State::ApcFirst.role(), Some(Role::Undecided));
        assert_eq!(State::DcsSmall.role(), Some(Role::Small));
        assert_eq!(State::ApcStream.role(), Some(Role::Stream));
        assert_eq!(State::SosPmSkip.role(), Some(Role::Skip));
    }

    #[test]
    fn representatives_classify_back_to_their_class() {
        for class in Class::ALL {
            for b in class.representatives() {
                assert_eq!(classify(*b), class);
            }
        }
    }
}
