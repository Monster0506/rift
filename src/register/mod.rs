#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Register {
    Unnamed,
    Named(u8),
    Numbered(u8),
    BlackHole,
    LastInsert,
    LastCommand,
    LastSearch,
}

impl Register {
    pub(crate) const fn from_char(ch: char) -> Option<Self> {
        match ch {
            '"' => Some(Self::Unnamed),
            'a'..='z' => Some(Self::Named(ch as u8 - b'a')),
            '0'..='9' => Some(Self::Numbered(ch as u8 - b'0')),
            '_' => Some(Self::BlackHole),
            '.' => Some(Self::LastInsert),
            ':' => Some(Self::LastCommand),
            '/' => Some(Self::LastSearch),
            _ => None,
        }
    }

    pub(crate) const fn name(self) -> char {
        match self {
            Self::Unnamed => '"',
            Self::Named(index) => (b'a' + index) as char,
            Self::Numbered(index) => (b'0' + index) as char,
            Self::BlackHole => '_',
            Self::LastInsert => '.',
            Self::LastCommand => ':',
            Self::LastSearch => '/',
        }
    }
}

#[cfg(test)]
mod tests;
