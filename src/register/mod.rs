pub(crate) mod persist;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Register {
    Unnamed,
    Named(u8),
    Mark(char),
    Numbered(u8),
    System,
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
            '+' => Some(Self::System),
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
            Self::Mark(name) => name,
            Self::Numbered(index) => (b'0' + index) as char,
            Self::System => '+',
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ListedRegister {
    pub(crate) register: Register,
    pub(crate) clip: Option<crate::clipboard::Clip>,
}

pub(crate) enum RegisterChange {
    Text(ListedRegister),
    Mark(char, Option<(usize, usize)>),
}

#[derive(Default)]
pub(crate) struct RegisterState {
    pub(crate) named: NamedRegisters,
    pub(crate) last_inserted: String,
    pub(crate) revision: u64,
    pub(crate) listed_revision: u64,
}

#[derive(Default)]
pub(crate) struct NamedRegisters {
    slots: [Option<crate::clipboard::Clip>; 26],
    directory: Option<std::path::PathBuf>,
}

impl NamedRegisters {
    #[cfg(any(feature = "plugins", test))]
    pub(crate) fn iter(&self) -> impl Iterator<Item = (char, &crate::clipboard::Clip)> {
        ('a'..='z')
            .zip(&self.slots)
            .filter_map(|(name, slot)| Some((name, slot.as_ref()?)))
    }

    pub(crate) fn get(&self, slot: u8) -> Option<&crate::clipboard::Clip> {
        self.slots[usize::from(slot)].as_ref()
    }
}

#[cfg(test)]
mod tests;
