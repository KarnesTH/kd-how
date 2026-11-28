use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use crate::core::command::{Command, Source};
use crate::core::entry::{Entry, EntryKind};
use crate::core::tokenizer::Tokenizer;
use crate::system::dirs::Dirs;

const MAGIC: &[u8; 8] = b"KDHOWIDX";
const VERSION: u32 = 2;
const FILE_NAME: &str = "index.bin";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Posting {
    pub entry_id: u32,
    pub term_freq: u16,
}

#[derive(Debug, PartialEq)]
pub struct Index {
    pub built_at: u64,
    pub language: String,
    pub commands: Vec<Command>,
    pub entries: Vec<Entry>,
    postings: HashMap<String, Vec<Posting>>,
    avg_entry_len: f32,
}

impl Index {
    /// Builds the inverted index. Every entry is tokenized from its text, its description and the
    /// name of its command; the token count is stored on the entry (capped at `u16::MAX`), each
    /// distinct term gets a posting with its frequency, and the average token count is computed.
    pub fn new(
        built_at: u64,
        language: &str,
        commands: Vec<Command>,
        mut entries: Vec<Entry>,
    ) -> Self {
        let mut postings: HashMap<String, Vec<Posting>> = HashMap::new();
        let mut total: u64 = 0;
        for (id, entry) in entries.iter_mut().enumerate() {
            let name = commands
                .get(entry.command_id as usize)
                .map_or("", |command| command.name.as_str());
            let terms = Tokenizer::terms(&format!("{name} {} {}", entry.text, entry.description));
            entry.token_count = u16::try_from(terms.len()).unwrap_or(u16::MAX);
            total += u64::from(entry.token_count);
            let mut counts: HashMap<String, u16> = HashMap::new();
            for term in terms {
                let count = counts.entry(term).or_default();
                *count = count.saturating_add(1);
            }
            for (term, term_freq) in counts {
                postings.entry(term).or_default().push(Posting {
                    entry_id: id as u32,
                    term_freq,
                });
            }
        }
        for list in postings.values_mut() {
            list.sort_by_key(|posting| posting.entry_id);
        }
        let avg_entry_len = if entries.is_empty() {
            0.0
        } else {
            total as f32 / entries.len() as f32
        };
        Index {
            built_at,
            language: language.to_string(),
            commands,
            entries,
            postings,
            avg_entry_len,
        }
    }

    /// Returns the postings of a normalized term sorted by entry id, empty when unknown.
    pub fn postings(&self, term: &str) -> &[Posting] {
        self.postings.get(term).map_or(&[], Vec::as_slice)
    }

    /// Returns the average token count of all entries.
    pub fn avg_entry_len(&self) -> f32 {
        self.avg_entry_len
    }

    /// Returns the command with this name.
    pub fn command(&self, name: &str) -> Option<&Command> {
        self.commands.iter().find(|command| command.name == name)
    }

    /// Returns `<data>/index.bin`.
    pub fn path() -> io::Result<PathBuf> {
        Ok(Dirs::data()?.join(FILE_NAME))
    }

    /// Reads and validates an index file. Fails with `InvalidData` on a wrong magic or version,
    /// unknown enum bytes, lengths beyond the file end, ids outside their list, invalid UTF-8 or
    /// trailing bytes.
    pub fn load(path: &Path) -> io::Result<Index> {
        let bytes = fs::read(path)?;
        let mut reader = ByteReader {
            bytes: &bytes,
            position: 0,
        };
        if reader.take(MAGIC.len())? != MAGIC || reader.u32()? != VERSION {
            return Err(invalid("not a kd-how index of this version"));
        }
        let built_at = reader.u64()?;
        let language = reader.string()?;
        let avg_entry_len = f32::from_bits(reader.u32()?);

        let count = reader.count(23)?;
        let mut commands = Vec::with_capacity(count);
        for _ in 0..count {
            let name = reader.string()?;
            let path = PathBuf::from(reader.string()?);
            let mtime = reader.u64()?;
            let source =
                Source::from_byte(reader.u8()?).ok_or_else(|| invalid("unknown source"))?;
            let summary = reader.string()?;
            let lines = reader.u16()? as usize;
            let mut synopsis = Vec::with_capacity(lines.min(reader.remaining() / 4));
            for _ in 0..lines {
                synopsis.push(reader.string()?);
            }
            commands.push(Command {
                name,
                path,
                mtime,
                source,
                summary,
                synopsis,
            });
        }

        let count = reader.count(16)?;
        let mut entries = Vec::with_capacity(count);
        for _ in 0..count {
            let command_id = reader.u32()?;
            if command_id as usize >= commands.len() {
                return Err(invalid("entry points to an unknown command"));
            }
            let kind =
                EntryKind::from_byte(reader.u8()?).ok_or_else(|| invalid("unknown entry kind"))?;
            let text = reader.string()?;
            let description = reader.string()?;
            let token_count = reader.u16()?;
            let dangerous = reader.u8()? != 0;
            entries.push(Entry {
                command_id,
                kind,
                text,
                description,
                token_count,
                dangerous,
            });
        }

        let count = reader.count(8)?;
        let mut postings = HashMap::with_capacity(count);
        for _ in 0..count {
            let term = reader.string()?;
            let length = reader.count(6)?;
            let mut list = Vec::with_capacity(length);
            for _ in 0..length {
                let entry_id = reader.u32()?;
                if entry_id as usize >= entries.len() {
                    return Err(invalid("posting points to an unknown entry"));
                }
                list.push(Posting {
                    entry_id,
                    term_freq: reader.u16()?,
                });
            }
            postings.insert(term, list);
        }
        if reader.remaining() != 0 {
            return Err(invalid("trailing bytes"));
        }
        Ok(Index {
            built_at,
            language,
            commands,
            entries,
            postings,
            avg_entry_len,
        })
    }

    /// Serializes the index, creates the parent directory with mode `0700`, writes
    /// `<path>.tmp` with mode `0600` and renames it onto the path. Fails with `InvalidInput`
    /// when a list or string is too long for its length field.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let mut writer = ByteWriter { out: Vec::new() };
        writer.out.extend_from_slice(MAGIC);
        writer.u32(VERSION);
        writer.u64(self.built_at);
        writer.string(&self.language)?;
        writer.u32(self.avg_entry_len.to_bits());

        writer.len(self.commands.len())?;
        for command in &self.commands {
            writer.string(&command.name)?;
            writer.string(&command.path.to_string_lossy())?;
            writer.u64(command.mtime);
            writer.u8(command.source.to_byte());
            writer.string(&command.summary)?;
            writer.u16(u16::try_from(command.synopsis.len()).map_err(|_| too_long())?);
            for line in &command.synopsis {
                writer.string(line)?;
            }
        }

        writer.len(self.entries.len())?;
        for entry in &self.entries {
            writer.u32(entry.command_id);
            writer.u8(entry.kind.to_byte());
            writer.string(&entry.text)?;
            writer.string(&entry.description)?;
            writer.u16(entry.token_count);
            writer.u8(u8::from(entry.dangerous));
        }

        let mut terms: Vec<&String> = self.postings.keys().collect();
        terms.sort();
        writer.len(terms.len())?;
        for term in terms {
            writer.string(term)?;
            let list = &self.postings[term];
            writer.len(list.len())?;
            for posting in list {
                writer.u32(posting.entry_id);
                writer.u16(posting.term_freq);
            }
        }

        if let Some(parent) = path.parent() {
            Dirs::ensure(parent)?;
        }
        let mut temp = path.as_os_str().to_owned();
        temp.push(".tmp");
        let temp = PathBuf::from(temp);
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&temp)?;
        file.write_all(&writer.out)?;
        file.sync_all()?;
        fs::rename(&temp, path)
    }
}

struct ByteWriter {
    out: Vec<u8>,
}

impl ByteWriter {
    fn u8(&mut self, value: u8) {
        self.out.push(value);
    }

    fn u16(&mut self, value: u16) {
        self.out.extend_from_slice(&value.to_le_bytes());
    }

    fn u32(&mut self, value: u32) {
        self.out.extend_from_slice(&value.to_le_bytes());
    }

    fn u64(&mut self, value: u64) {
        self.out.extend_from_slice(&value.to_le_bytes());
    }

    /// Appends a list or string length as `u32`, fails when it does not fit.
    fn len(&mut self, length: usize) -> io::Result<()> {
        self.u32(u32::try_from(length).map_err(|_| too_long())?);
        Ok(())
    }

    /// Appends the `u32` byte length and the UTF-8 bytes of the text.
    fn string(&mut self, text: &str) -> io::Result<()> {
        self.len(text.len())?;
        self.out.extend_from_slice(text.as_bytes());
        Ok(())
    }
}

struct ByteReader<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl<'a> ByteReader<'a> {
    /// Returns the number of unread bytes.
    fn remaining(&self) -> usize {
        self.bytes.len() - self.position
    }

    /// Returns the next `length` bytes, fails when fewer are left.
    fn take(&mut self, length: usize) -> io::Result<&'a [u8]> {
        if length > self.remaining() {
            return Err(invalid("unexpected end of file"));
        }
        let slice = &self.bytes[self.position..self.position + length];
        self.position += length;
        Ok(slice)
    }

    fn u8(&mut self) -> io::Result<u8> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> io::Result<u16> {
        Ok(u16::from_le_bytes(
            self.take(2)?.try_into().expect("2 bytes"),
        ))
    }

    fn u32(&mut self) -> io::Result<u32> {
        Ok(u32::from_le_bytes(
            self.take(4)?.try_into().expect("4 bytes"),
        ))
    }

    fn u64(&mut self) -> io::Result<u64> {
        Ok(u64::from_le_bytes(
            self.take(8)?.try_into().expect("8 bytes"),
        ))
    }

    /// Reads a `u32` count and fails when the items cannot fit into the rest of the file at
    /// `min_size` bytes each.
    fn count(&mut self, min_size: usize) -> io::Result<usize> {
        let count = self.u32()? as usize;
        if count.saturating_mul(min_size) > self.remaining() {
            return Err(invalid("count exceeds file size"));
        }
        Ok(count)
    }

    /// Reads a `u32` length followed by that many UTF-8 bytes.
    fn string(&mut self) -> io::Result<String> {
        let length = self.u32()? as usize;
        String::from_utf8(self.take(length)?.to_vec()).map_err(|_| invalid("invalid UTF-8"))
    }
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, message.to_string())
}

fn too_long() -> io::Error {
    io::Error::new(ErrorKind::InvalidInput, "value too long for index.bin")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;

    fn unzip_index() -> Index {
        let commands = vec![Command {
            name: "unzip".into(),
            path: PathBuf::from("/usr/bin/unzip"),
            mtime: 1_700_000_000,
            source: Source::Man,
            summary: "list, test and extract compressed files in a ZIP archive".into(),
            synopsis: vec!["unzip [-Z] [-cflptTuvz[abjnoqsCDKLMUVWX$/:^]] file[.zip] [file(s) ...] [-x xfile(s) ...] [-d exdir]".into()],
        }];
        let entries = vec![
            Entry::new(
                0,
                EntryKind::Summary,
                "unzip",
                "list, test and extract compressed files in a ZIP archive",
                false,
            ),
            Entry::new(
                0,
                EntryKind::Option,
                "-d exdir",
                "An optional directory to which to extract files.",
                false,
            ),
            Entry::new(
                0,
                EntryKind::Example,
                "unzip -j letters",
                "To extract all members of letters.zip into the current directory only",
                false,
            ),
        ];
        Index::new(42, "en", commands, entries)
    }

    fn temp_file(tag: &str) -> PathBuf {
        env::temp_dir()
            .join(format!("kd-how-index-{tag}-{}", std::process::id()))
            .join(FILE_NAME)
    }

    #[test]
    fn builds_postings_with_frequencies() {
        let index = unzip_index();
        let extract: Vec<u32> = index
            .postings("extract")
            .iter()
            .map(|posting| posting.entry_id)
            .collect();
        assert_eq!(extract, [0, 1, 2]);
        assert_eq!(
            index.postings("unzip")[0],
            Posting {
                entry_id: 0,
                term_freq: 2
            }
        );
        assert_eq!(index.entries[1].token_count, 10);
        assert!(index.postings("nothing").is_empty());
        assert!(index.avg_entry_len() > 0.0);
    }

    #[test]
    fn save_and_load_round_trip() {
        let path = temp_file("roundtrip");
        let index = unzip_index();
        index.save(&path).unwrap();
        assert_eq!(Index::load(&path).unwrap(), index);
        let mode = fs::metadata(&path).unwrap().permissions();
        assert_eq!(
            std::os::unix::fs::PermissionsExt::mode(&mode) & 0o777,
            0o600
        );
        assert!(!path.with_extension("bin.tmp").exists());
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn rejects_broken_files() {
        let path = temp_file("broken");
        unzip_index().save(&path).unwrap();
        let good = fs::read(&path).unwrap();

        let mut cases: Vec<Vec<u8>> = Vec::new();
        cases.push(good[..good.len() - 1].to_vec());
        cases.push([good.as_slice(), &[0]].concat());
        let mut magic = good.clone();
        magic[0] = b'X';
        cases.push(magic);
        let mut version = good.clone();
        version[8] = 99;
        cases.push(version);
        let mut huge = good.clone();
        huge[30..34].copy_from_slice(&u32::MAX.to_le_bytes());
        cases.push(huge);

        for (number, bytes) in cases.iter().enumerate() {
            fs::write(&path, bytes).unwrap();
            let error = Index::load(&path).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::InvalidData, "case {number}");
        }
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn rejects_entries_pointing_nowhere() {
        let path = temp_file("ids");
        let mut index = unzip_index();
        index.entries[0].command_id = 7;
        index.save(&path).unwrap();
        assert_eq!(
            Index::load(&path).unwrap_err().kind(),
            ErrorKind::InvalidData
        );
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}
