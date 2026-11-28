use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use crate::system::dirs::Dirs;

const FILE_NAME: &str = "examples.txt";

#[derive(Clone, Debug, PartialEq)]
pub struct Example {
    pub id: u32,
    pub command: String,
    pub line: String,
    pub description: String,
    pub tags: Vec<String>,
}

#[derive(Debug, PartialEq)]
pub enum Issue {
    UnknownKey { line: usize, key: String },
    Unparsable { line: usize },
    Incomplete { line: usize, id: u32 },
    DuplicateId { line: usize, id: u32 },
}

pub struct Examples {
    path: PathBuf,
    text: String,
    pub items: Vec<Example>,
    pub issues: Vec<Issue>,
}

impl Examples {
    /// Returns `<data>/examples.txt`.
    pub fn path() -> io::Result<PathBuf> {
        Ok(Dirs::data()?.join(FILE_NAME))
    }

    /// Reads and parses the file; a missing file gives an empty list. Blocks start with `[id]`,
    /// followed by `key = value` lines for `command`, `line`, `description` and `tags`
    /// (whitespace separated). Empty lines and `#` comments are skipped. Unknown keys, lines
    /// without `=`, blocks without `command` or `line` and repeated ids are collected as issues
    /// with their 1-based line number; such blocks are left out.
    pub fn load(path: &Path) -> io::Result<Self> {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == ErrorKind::NotFound => String::new(),
            Err(error) => return Err(error),
        };
        let mut examples = Examples {
            path: path.to_path_buf(),
            text,
            items: Vec::new(),
            issues: Vec::new(),
        };
        examples.parse();
        Ok(examples)
    }

    /// Appends a block with the next free id (highest id plus one) to the file and returns the
    /// id. Line breaks in the values are replaced by spaces.
    pub fn add(
        &mut self,
        command: &str,
        line: &str,
        description: &str,
        tags: &[String],
    ) -> io::Result<u32> {
        let id = self.items.iter().map(|item| item.id).max().unwrap_or(0) + 1;
        let clean = |value: &str| value.replace(['\r', '\n'], " ").trim().to_string();
        let block = format!(
            "[{id}]\ncommand = {}\nline = {}\ndescription = {}\ntags = {}\n",
            clean(command),
            clean(line),
            clean(description),
            clean(&tags.join(" "))
        );
        if !self.text.is_empty() {
            if !self.text.ends_with('\n') {
                self.text.push('\n');
            }
            self.text.push('\n');
        }
        self.text.push_str(&block);
        self.write()?;
        self.parse();
        Ok(id)
    }

    /// Removes the block of the id, from its `[id]` line up to the next block header, and keeps
    /// every other line of the file as it is. Returns false when the id does not exist.
    pub fn remove(&mut self, id: u32) -> io::Result<bool> {
        let header = format!("[{id}]");
        let lines: Vec<&str> = self.text.lines().collect();
        let Some(start) = lines.iter().position(|line| line.trim() == header) else {
            return Ok(false);
        };
        let end = lines[start + 1..]
            .iter()
            .position(|line| Self::header(line).is_some())
            .map_or(lines.len(), |offset| start + 1 + offset);
        let mut kept: Vec<&str> = lines[..start].to_vec();
        kept.extend_from_slice(&lines[end..]);
        while kept.last().is_some_and(|line| line.trim().is_empty()) {
            kept.pop();
        }
        self.text = if kept.is_empty() {
            String::new()
        } else {
            kept.join("\n") + "\n"
        };
        self.write()?;
        self.parse();
        Ok(true)
    }

    /// Parses `text` into `items` and `issues`.
    fn parse(&mut self) {
        self.items.clear();
        self.issues.clear();
        let mut current: Option<(usize, Example)> = None;
        let text = std::mem::take(&mut self.text);
        for (number, raw) in text.lines().enumerate() {
            let number = number + 1;
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some(id) = Self::header(line) {
                self.finish(current.take());
                let example = Example {
                    id,
                    command: String::new(),
                    line: String::new(),
                    description: String::new(),
                    tags: Vec::new(),
                };
                current = Some((number, example));
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                self.issues.push(Issue::Unparsable { line: number });
                continue;
            };
            let Some((_, example)) = current.as_mut() else {
                self.issues.push(Issue::Unparsable { line: number });
                continue;
            };
            let value = value.trim().to_string();
            match key.trim() {
                "command" => example.command = value,
                "line" => example.line = value,
                "description" => example.description = value,
                "tags" => example.tags = value.split_whitespace().map(str::to_string).collect(),
                key => self.issues.push(Issue::UnknownKey {
                    line: number,
                    key: key.to_string(),
                }),
            }
        }
        self.finish(current);
        self.text = text;
    }

    /// Adds a finished block to `items`, or records an issue when `command` or `line` is
    /// missing or the id is taken.
    fn finish(&mut self, block: Option<(usize, Example)>) {
        let Some((line, example)) = block else {
            return;
        };
        if example.command.is_empty() || example.line.is_empty() {
            self.issues.push(Issue::Incomplete {
                line,
                id: example.id,
            });
        } else if self.items.iter().any(|item| item.id == example.id) {
            self.issues.push(Issue::DuplicateId {
                line,
                id: example.id,
            });
        } else {
            self.items.push(example);
        }
    }

    /// Returns the id of a `[n]` header line.
    fn header(line: &str) -> Option<u32> {
        line.trim()
            .strip_prefix('[')?
            .strip_suffix(']')?
            .parse()
            .ok()
    }

    /// Writes `text` to `<path>.tmp` with mode `0600` and renames it onto the path, creating the
    /// parent directory with mode `0700`.
    fn write(&self) -> io::Result<()> {
        if let Some(parent) = self.path.parent() {
            Dirs::ensure(parent)?;
        }
        let mut temp = self.path.as_os_str().to_owned();
        temp.push(".tmp");
        let temp = PathBuf::from(temp);
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&temp)?;
        file.write_all(self.text.as_bytes())?;
        file.sync_all()?;
        fs::rename(&temp, &self.path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;

    fn temp_path(tag: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("kd-how-examples-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir.join(FILE_NAME)
    }

    #[test]
    fn missing_file_is_empty() {
        let examples = Examples::load(&temp_path("missing")).unwrap();
        assert!(examples.items.is_empty() && examples.issues.is_empty());
    }

    #[test]
    fn add_remove_and_keep_comments() {
        let path = temp_path("edit");
        Dirs::ensure(path.parent().unwrap()).unwrap();
        fs::write(&path, "# eigene Befehle\n").unwrap();
        let mut examples = Examples::load(&path).unwrap();

        let tags = vec!["zip".to_string(), "ordner".to_string()];
        let first = examples
            .add(
                "unzip",
                "unzip <archive> \"<folder>/*\"",
                "Ordner aus einem ZIP-Archiv\nentpacken",
                &tags,
            )
            .unwrap();
        let second = examples
            .add(
                "find",
                "find <path> -type f -mtime +<days> -delete",
                "Alte Dateien löschen",
                &[],
            )
            .unwrap();
        assert_eq!((first, second), (1, 2));

        let reloaded = Examples::load(&path).unwrap();
        assert_eq!(reloaded.items.len(), 2);
        assert_eq!(
            reloaded.items[0].description,
            "Ordner aus einem ZIP-Archiv entpacken"
        );
        assert_eq!(reloaded.items[0].tags, tags);

        let mut examples = reloaded;
        assert!(examples.remove(1).unwrap());
        assert!(!examples.remove(9).unwrap());
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("# eigene Befehle\n"));
        assert!(!text.contains("unzip"));
        assert_eq!(Examples::load(&path).unwrap().items[0].id, 2);
        assert_eq!(
            examples.add("tar", "tar -xf <archive>", "", &[]).unwrap(),
            3
        );
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn reports_issues_with_line_numbers() {
        let path = temp_path("issues");
        Dirs::ensure(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            "stray = 1\n[1]\ncommand = ls\nline = ls -la\ncolour = red\nnonsense\n[2]\ncommand = ls\n[1]\ncommand = ls\nline = ls\n",
        )
            .unwrap();
        let examples = Examples::load(&path).unwrap();
        assert_eq!(examples.items.len(), 1);
        assert_eq!(
            examples.issues,
            [
                Issue::Unparsable { line: 1 },
                Issue::UnknownKey {
                    line: 5,
                    key: "colour".into()
                },
                Issue::Unparsable { line: 6 },
                Issue::Incomplete { line: 7, id: 2 },
                Issue::DuplicateId { line: 9, id: 1 },
            ]
        );
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}
