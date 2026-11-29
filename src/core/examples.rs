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
    text: String,
    pub items: Vec<Example>,
    pub issues: Vec<Issue>,
}

impl Examples {
    /// Parses the text of `examples.txt`. Blocks start with `[id]`, followed by `key = value`
    /// lines for `command`, `line`, `description` and `tags` (whitespace separated). Empty lines
    /// and `#` comments are skipped. Unknown keys, lines without `=`, blocks without `command`
    /// or `line` and repeated ids are collected as issues with their 1-based line number; such
    /// blocks are left out.
    pub fn parse(text: &str) -> Self {
        let mut examples = Examples {
            text: text.to_string(),
            items: Vec::new(),
            issues: Vec::new(),
        };
        examples.read();
        examples
    }

    /// The text as it is to be written back.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Appends a block with the next free id (highest id plus one) and returns the id. Line
    /// breaks in the values are replaced by spaces.
    pub fn add(&mut self, command: &str, line: &str, description: &str, tags: &[String]) -> u32 {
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
        self.read();
        id
    }

    /// Removes the block of the id, from its `[id]` line up to the next block header, and keeps
    /// every other line as it is. Returns false when the id does not exist.
    pub fn remove(&mut self, id: u32) -> bool {
        let header = format!("[{id}]");
        let lines: Vec<&str> = self.text.lines().collect();
        let Some(start) = lines.iter().position(|line| line.trim() == header) else {
            return false;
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
        self.read();
        true
    }

    /// Parses `text` into `items` and `issues`.
    fn read(&mut self) {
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_text_has_no_examples() {
        let examples = Examples::parse("");
        assert!(examples.items.is_empty() && examples.issues.is_empty());
    }

    #[test]
    fn adds_and_removes_and_keeps_comments() {
        let mut examples = Examples::parse("# eigene Befehle\n");
        let tags = vec!["zip".to_string(), "ordner".to_string()];
        let first = examples.add(
            "unzip",
            "unzip archiv.zip \"ordner/*\"",
            "Ordner aus einem ZIP-Archiv\nentpacken",
            &tags,
        );
        let second = examples.add(
            "find",
            "find . -mtime +30 -delete",
            "Alte Dateien löschen",
            &[],
        );
        assert_eq!((first, second), (1, 2));

        let mut reloaded = Examples::parse(examples.text());
        assert_eq!(reloaded.items.len(), 2);
        assert_eq!(
            reloaded.items[0].description,
            "Ordner aus einem ZIP-Archiv entpacken"
        );
        assert_eq!(reloaded.items[0].tags, tags);

        assert!(reloaded.remove(1));
        assert!(!reloaded.remove(9));
        assert!(reloaded.text().starts_with("# eigene Befehle\n"));
        assert!(!reloaded.text().contains("unzip"));
        assert_eq!(reloaded.items[0].id, 2);
        assert_eq!(reloaded.add("tar", "tar -xf archiv.tar", "", &[]), 3);
    }

    #[test]
    fn reports_issues_with_line_numbers() {
        let examples = Examples::parse(
            "stray = 1\n[1]\ncommand = ls\nline = ls -la\ncolour = red\nnonsense\n[2]\ncommand = ls\n[1]\ncommand = ls\nline = ls\n",
        );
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
    }
}
