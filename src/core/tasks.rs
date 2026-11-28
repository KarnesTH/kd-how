use std::collections::{HashMap, HashSet};
use std::env;
use std::fs;
use std::os::unix::fs::PermissionsExt;

use serde::Deserialize;

use crate::core::parser::Slots;

const CATALOG: &str = include_str!("../../data/tasks.json");
const GERMAN: &str = include_str!("../../data/tasks.de.json");
const ENGLISH: &str = include_str!("../../data/tasks.en.json");
const SAFE: &str = "._-/~*+:@=,%";

#[derive(Deserialize)]
struct Catalog {
    tasks: Vec<Task>,
}

#[derive(Deserialize)]
pub struct Task {
    pub id: String,
    #[serde(default)]
    pub ext: Option<String>,
    #[serde(default)]
    pub features: Vec<String>,
    pub danger: bool,
    pub commands: Vec<Template>,
}

#[derive(Deserialize)]
pub struct Template {
    pub tool: String,
    pub line: String,
}

#[derive(Deserialize)]
struct LanguagePack {
    stopwords: Vec<String>,
    placeholders: HashMap<String, String>,
    tasks: HashMap<String, TaskText>,
}

#[derive(Deserialize)]
struct TaskText {
    title: String,
    description: String,
    phrases: Vec<String>,
}

#[derive(Debug, PartialEq)]
pub struct Answer {
    pub task: String,
    pub title: String,
    pub line: String,
    pub description: String,
    pub tool: String,
    pub installed: bool,
    pub danger: bool,
}

pub struct Tasks {
    pub list: Vec<Task>,
    german: LanguagePack,
    english: LanguagePack,
    installed: HashSet<String>,
}

impl Tasks {
    /// Parses the embedded catalog and language files and checks that every task has a title,
    /// description and phrases in both languages and that every placeholder has a default.
    /// Reads the installed tools from `$PATH`.
    pub fn load() -> Result<Self, String> {
        let catalog: Catalog =
            serde_json::from_str(CATALOG).map_err(|error| format!("tasks.json: {error}"))?;
        let german: LanguagePack =
            serde_json::from_str(GERMAN).map_err(|error| format!("tasks.de.json: {error}"))?;
        let english: LanguagePack =
            serde_json::from_str(ENGLISH).map_err(|error| format!("tasks.en.json: {error}"))?;
        for task in &catalog.tasks {
            for (name, pack) in [("de", &german), ("en", &english)] {
                let text = pack
                    .tasks
                    .get(&task.id)
                    .ok_or(format!("{}: no {name} text", task.id))?;
                let lines = task.commands.iter().map(|command| command.line.as_str());
                for placeholder in lines
                    .chain([text.title.as_str(), text.description.as_str()])
                    .flat_map(Self::placeholders)
                {
                    if !pack.placeholders.contains_key(placeholder) {
                        return Err(format!(
                            "{}: no {name} default for {{{placeholder}}}",
                            task.id
                        ));
                    }
                }
            }
        }
        Ok(Tasks {
            list: catalog.tasks,
            german,
            english,
            installed: Self::installed_tools(),
        })
    }

    /// Returns the stopwords of both languages.
    pub fn stopwords(&self) -> Vec<String> {
        self.german
            .stopwords
            .iter()
            .chain(&self.english.stopwords)
            .cloned()
            .collect()
    }

    /// Returns every training phrase of both languages with the index of its task.
    pub fn phrases(&self) -> Vec<(usize, &str)> {
        let mut phrases = Vec::new();
        for (index, task) in self.list.iter().enumerate() {
            for pack in [&self.german, &self.english] {
                for phrase in &pack.tasks[&task.id].phrases {
                    phrases.push((index, phrase.as_str()));
                }
            }
        }
        phrases
    }

    /// Returns the index of the task with this id.
    pub fn index(&self, id: &str) -> Option<usize> {
        self.list.iter().position(|task| task.id == id)
    }

    /// Builds the answer of a task: the first template whose tool is installed (otherwise the
    /// first one, marked as not installed), its placeholders filled from the slots in the order
    /// they appear, the rest with the language defaults, and title and description with the same
    /// values.
    pub fn answer(&self, index: usize, slots: &Slots, german: bool) -> Answer {
        let task = &self.list[index];
        let pack = if german { &self.german } else { &self.english };
        let text = &pack.tasks[&task.id];
        let template = task
            .commands
            .iter()
            .find(|command| self.installed.contains(&command.tool))
            .unwrap_or(&task.commands[0]);

        let mut values: HashMap<&str, String> = HashMap::new();
        let mut taken: HashMap<&str, usize> = HashMap::new();
        for placeholder in
            Self::placeholders(&template.line).chain(Self::placeholders(&text.description))
        {
            if values.contains_key(placeholder) {
                continue;
            }
            let value = Self::slot_value(placeholder, slots, &mut taken).unwrap_or_else(|| {
                let default = pack.placeholders[placeholder].clone();
                match (placeholder, &task.ext) {
                    ("archive", Some(ext)) => format!("{default}.{ext}"),
                    _ => default,
                }
            });
            values.insert(placeholder, value);
        }

        Answer {
            task: task.id.clone(),
            title: Self::fill(&text.title, &values, false),
            line: Self::fill(&template.line, &values, true),
            description: Self::fill(&text.description, &values, false),
            tool: template.tool.clone(),
            installed: self.installed.contains(&template.tool),
            danger: task.danger,
        }
    }

    /// Takes the next unused value for a placeholder from the slot lists that fit it.
    fn slot_value<'a>(
        placeholder: &'a str,
        slots: &Slots,
        taken: &mut HashMap<&'a str, usize>,
    ) -> Option<String> {
        let sources: Vec<(&str, &Vec<String>)> = match placeholder {
            "archive" => vec![("archives", &slots.archives)],
            "file" => vec![("files", &slots.files), ("paths", &slots.paths)],
            "folder" | "target" | "path" | "source" | "link" => vec![("paths", &slots.paths)],
            "old" | "new" => vec![
                ("files", &slots.files),
                ("paths", &slots.paths),
                ("quotes", &slots.quotes),
            ],
            "pattern" | "text" | "user" | "group" | "name" => vec![("quotes", &slots.quotes)],
            "url" => vec![("urls", &slots.urls)],
            "days" => return slots.days.map(|days| days.to_string()),
            "size" => return slots.size.clone(),
            _ => return None,
        };
        for (name, list) in sources {
            let next = taken.entry(name).or_insert(0);
            if let Some(value) = list.get(*next) {
                *next += 1;
                return Some(value.clone());
            }
        }
        None
    }

    /// Replaces every `{name}` in the text. For a command line, values with characters outside
    /// letters, digits and `._-/~*+:@=,%` are put in single quotes, or, inside an existing pair
    /// of quotes, have `"`, `\`, `$` and backticks removed.
    fn fill(text: &str, values: &HashMap<&str, String>, command: bool) -> String {
        let mut out = String::new();
        let mut rest = text;
        while let Some(start) = rest.find('{') {
            let Some(length) = rest[start..].find('}') else {
                break;
            };
            out.push_str(&rest[..start]);
            let name = &rest[start + 1..start + length];
            let value = values.get(name).cloned().unwrap_or_default();
            let quoted = out.matches(['"', '\'']).count() % 2 == 1;
            let value = if !command
                || value
                    .chars()
                    .all(|c| c.is_alphanumeric() || SAFE.contains(c))
            {
                value
            } else if quoted {
                value.chars().filter(|c| !"\"\\$`'".contains(*c)).collect()
            } else {
                format!("'{}'", value.replace('\'', "'\\''"))
            };
            out.push_str(&value);
            rest = &rest[start + length + 1..];
        }
        out.push_str(rest);
        out
    }

    /// Yields the names of all `{name}` placeholders in the text.
    fn placeholders(text: &str) -> impl Iterator<Item = &str> {
        text.split('{')
            .skip(1)
            .filter_map(|part| part.split_once('}').map(|(name, _)| name))
    }

    /// Collects the names of all executable files in the `$PATH` directories.
    fn installed_tools() -> HashSet<String> {
        let mut tools = HashSet::new();
        let Some(path) = env::var_os("PATH") else {
            return tools;
        };
        for dir in env::split_paths(&path).filter(|dir| dir.is_absolute()) {
            let Ok(entries) = fs::read_dir(dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let executable = fs::metadata(entry.path())
                    .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0);
                if executable && let Ok(name) = entry.file_name().into_string() {
                    tools.insert(name);
                }
            }
        }
        tools
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::parser::Parser;

    #[test]
    fn catalog_is_complete() {
        let tasks = Tasks::load().unwrap();
        for task in &tasks.list {
            assert!(!task.commands.is_empty(), "{}", task.id);
            for pack in [&tasks.german, &tasks.english] {
                assert!(pack.tasks[&task.id].phrases.len() >= 3, "{}", task.id);
            }
        }
        let ids: HashSet<&str> = tasks.list.iter().map(|task| task.id.as_str()).collect();
        assert_eq!(ids.len(), tasks.list.len());
        assert_eq!(tasks.german.tasks.len(), tasks.list.len());
        assert_eq!(tasks.english.tasks.len(), tasks.list.len());
    }

    #[test]
    fn fills_the_example_with_defaults() {
        let mut tasks = Tasks::load().unwrap();
        tasks.installed = ["unzip".to_string()].into();
        let index = tasks.index("zip.extract.select").unwrap();
        let answer = tasks.answer(index, &Slots::default(), true);
        assert_eq!(answer.line, "unzip archiv.zip \"ordner/unterordner/*\"");
        assert!(answer.installed);
        assert!(
            answer
                .description
                .starts_with("Entpackt aus archiv.zip nur den Inhalt von ordner/unterordner.")
        );
    }

    #[test]
    fn fills_slots_from_the_input_and_falls_back_to_the_next_tool() {
        let mut tasks = Tasks::load().unwrap();
        tasks.installed = ["bsdtar".to_string()].into();
        let query = Parser::new(&[]).parse("backup.zip nach /srv/daten entpacken");
        let answer = tasks.answer(tasks.index("zip.extract.to").unwrap(), &query.slots, false);
        assert_eq!(answer.line, "bsdtar -xf backup.zip -C /srv/daten");
        assert_eq!(answer.tool, "bsdtar");
    }

    #[test]
    fn marks_missing_tools() {
        let mut tasks = Tasks::load().unwrap();
        tasks.installed = HashSet::new();
        let answer = tasks.answer(tasks.index("7z.extract").unwrap(), &Slots::default(), true);
        assert_eq!(answer.line, "7z x archiv.7z");
        assert!(!answer.installed);
    }

    #[test]
    fn quotes_unsafe_values() {
        let mut tasks = Tasks::load().unwrap();
        tasks.installed = ["find".to_string(), "grep".to_string()].into();
        let query = Parser::new(&[]).parse("suche \"hello $(rm) world\" in ~/my docs");
        let answer = tasks.answer(tasks.index("grep.text").unwrap(), &query.slots, true);
        assert_eq!(answer.line, "grep -rn \"hello (rm) world\" ~/my");
        let slots = Slots {
            paths: vec!["/tmp/a b".into()],
            ..Slots::default()
        };
        let answer = tasks.answer(tasks.index("dir.size").unwrap(), &slots, true);
        assert_eq!(answer.line, "du -sh '/tmp/a b'");
    }
}
