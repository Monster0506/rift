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

pub(crate) fn typed_text(commands: &[crate::command::Command]) -> String {
    use crate::action::Motion;
    use crate::command::Command;

    let mut text = String::new();
    for command in commands {
        match *command {
            Command::TypeChar(ch) => text.push(ch),
            Command::DeleteMotion(Motion::Left, count) => {
                for _ in 0..count {
                    text.pop();
                }
            }
            Command::DeleteMotion(Motion::PreviousWord, count) => {
                for _ in 0..count {
                    let end = text.trim_end_matches(char::is_whitespace).len();
                    text.truncate(end);
                    let end = text.trim_end_matches(|ch: char| !ch.is_whitespace()).len();
                    text.truncate(end);
                }
            }
            _ => {}
        }
    }
    text
}

pub(crate) struct NamedRegisters {
    slots: [Option<crate::clipboard::Clip>; 26],
}

impl Default for NamedRegisters {
    fn default() -> Self {
        Self {
            slots: std::array::from_fn(|_| None),
        }
    }
}

impl NamedRegisters {
    pub(crate) fn get(&self, slot: u8) -> Option<&crate::clipboard::Clip> {
        self.slots[usize::from(slot)].as_ref()
    }

    pub(crate) fn set(&mut self, slot: u8, clip: crate::clipboard::Clip) {
        self.slots[usize::from(slot)] = Some(clip);
    }
}

#[cfg(test)]
mod tests;
