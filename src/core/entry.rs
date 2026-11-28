#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    Example,
    Option,
    Summary,
}

impl EntryKind {
    /// Returns the byte stored in `index.bin`.
    pub fn to_byte(self) -> u8 {
        match self {
            EntryKind::Example => 0,
            EntryKind::Option => 1,
            EntryKind::Summary => 2,
        }
    }

    /// Returns the kind for a stored byte, `None` for unknown values.
    pub fn from_byte(byte: u8) -> Option<Self> {
        match byte {
            0 => Some(EntryKind::Example),
            1 => Some(EntryKind::Option),
            2 => Some(EntryKind::Summary),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub command_id: u32,
    pub kind: EntryKind,
    pub text: String,
    pub description: String,
    pub token_count: u16,
    pub dangerous: bool,
}

impl Entry {
    /// Creates an entry with token count 0; `Index::new` sets it.
    pub fn new(
        command_id: u32,
        kind: EntryKind,
        text: &str,
        description: &str,
        dangerous: bool,
    ) -> Self {
        Entry {
            command_id,
            kind,
            text: text.to_string(),
            description: description.to_string(),
            token_count: 0,
            dangerous,
        }
    }
}
