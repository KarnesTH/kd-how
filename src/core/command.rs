use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Man,
    NameOnly,
}

impl Source {
    /// Returns the byte stored in `index.bin`.
    pub fn to_byte(self) -> u8 {
        match self {
            Source::Man => 0,
            Source::NameOnly => 1,
        }
    }

    /// Returns the source for a stored byte, `None` for unknown values.
    pub fn from_byte(byte: u8) -> Option<Self> {
        match byte {
            0 => Some(Source::Man),
            1 => Some(Source::NameOnly),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Command {
    pub name: String,
    pub path: PathBuf,
    pub mtime: u64,
    pub source: Source,
    pub summary: String,
    pub synopsis: Vec<String>,
}
