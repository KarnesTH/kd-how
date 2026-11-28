use std::collections::HashSet;
use std::env;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};

use super::fnv;

const FALLBACK_MANPATH: &str = "/usr/local/share/man:/usr/share/man";
const SECTIONS: &[&str] = &["1", "8"];
const GERMAN_DIRS: &[&str] = &["de", "de_DE", "de_DE.UTF-8", "de_DE.utf8"];
const COMPRESSIONS: &[&str] = &["gz", "bz2", "xz", "zst", "lzma", "Z"];
const PAGE_WIDTH: &str = "1000";
const NAME_HEADERS: &[&str] = &["NAME", "BEZEICHNUNG"];
const SYNOPSIS_HEADERS: &[&str] = &["SYNOPSIS", "ÜBERSICHT"];
const DESCRIPTION_HEADERS: &[&str] = &["DESCRIPTION", "BESCHREIBUNG"];
const SKIPPED_HEADERS: &[&str] = &[
    "SEE ALSO",
    "SIEHE AUCH",
    "AUTHOR",
    "AUTHORS",
    "AUTOR",
    "AUTOREN",
    "BUGS",
    "FEHLER",
    "REPORTING BUGS",
    "FEHLER MELDEN",
    "BUG REPORTS",
    "COPYRIGHT",
    "HISTORY",
    "GESCHICHTE",
    "ÜBERSETZUNG",
    "COLOPHON",
    "KOLOPHON",
    "AVAILABILITY",
    "VERFÜGBARKEIT",
];
const GENERIC_OPTIONS: &[&str] = &["--help", "--version", "--usage"];
const MAX_TAG: usize = 80;
const MAX_TEXT: usize = 1200;
const MIN_EXPLANATION: usize = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Kind {
    Synopsis,
    Option,
    Example,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub kind: Kind,
    pub line: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Page {
    pub name: String,
    pub section: String,
    pub summary: String,
    pub english: bool,
    pub entries: Vec<Entry>,
}

pub struct Source {
    name: String,
    section: String,
    path: PathBuf,
    english: bool,
}

pub struct Sources {
    pub list: Vec<Source>,
    pub fingerprint: u64,
}

#[derive(Serialize, Deserialize)]
pub struct Manual {
    pub fingerprint: u64,
    pub pages: Vec<Page>,
}

impl Manual {
    /// Collects the man pages of sections 1 and 8 from every `manpath` directory whose command
    /// is installed in `$PATH`. With `german` the `de` subdirectories are searched first, a
    /// command keeps the first page found. The fingerprint hashes path, size and modification
    /// time of every chosen page.
    pub fn sources(german: bool) -> Sources {
        let installed = Self::installed();
        let dirs = Self::manpath();
        let mut roots: Vec<(PathBuf, bool)> = Vec::new();
        if german {
            for dir in &dirs {
                roots.extend(GERMAN_DIRS.iter().map(|sub| (dir.join(sub), false)));
            }
        }
        roots.extend(dirs.iter().map(|dir| (dir.clone(), true)));

        let mut seen = HashSet::new();
        let mut list = Vec::new();
        for (root, english) in roots {
            for section in SECTIONS {
                let Ok(entries) = fs::read_dir(root.join(format!("man{section}"))) else {
                    continue;
                };
                let mut files: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
                files.sort();
                for path in files {
                    let Some((name, page_section)) = Self::page_name(&path) else {
                        continue;
                    };
                    if !page_section.starts_with(section)
                        || !installed.contains(&name)
                        || !seen.insert(name.clone())
                    {
                        continue;
                    }
                    list.push(Source {
                        name,
                        section: page_section,
                        path,
                        english,
                    });
                }
            }
        }

        let mut state = Vec::new();
        for source in &list {
            let meta = fs::metadata(&source.path).ok();
            let size = meta.as_ref().map_or(0, |meta| meta.len());
            let time = meta
                .and_then(|meta| meta.modified().ok())
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |time| time.as_secs());
            state.extend_from_slice(source.path.to_string_lossy().as_bytes());
            state.extend_from_slice(&size.to_le_bytes());
            state.extend_from_slice(&time.to_le_bytes());
        }
        Sources {
            list,
            fingerprint: fnv(&state),
        }
    }

    /// Reads a manual saved with `to_json`; `None` when it is broken or its fingerprint
    /// differs.
    pub fn from_json(text: &str, fingerprint: u64) -> Option<Manual> {
        let manual: Manual = serde_json::from_str(text).ok()?;
        (manual.fingerprint == fingerprint).then_some(manual)
    }

    /// Serializes the manual as JSON.
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    /// Renders and parses every page with `man -l`, spread over all CPU cores. `done` is called
    /// after each page. Pages that fail to render are left out.
    pub fn build(sources: Sources, done: &(dyn Fn() + Sync)) -> Manual {
        let next = AtomicUsize::new(0);
        let pages = Mutex::new(Vec::new());
        let workers = thread::available_parallelism().map_or(4, |count| count.get());
        thread::scope(|scope| {
            for _ in 0..workers {
                scope.spawn(|| {
                    loop {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        let Some(source) = sources.list.get(index) else {
                            break;
                        };
                        if let Some(text) = Self::render(&source.path) {
                            let page = Self::parse(source, &text);
                            if let Ok(mut pages) = pages.lock() {
                                pages.push((index, page));
                            }
                        }
                        done();
                    }
                });
            }
        });
        let mut pages = pages.into_inner().unwrap_or_default();
        pages.sort_by_key(|(index, _)| *index);
        Manual {
            fingerprint: sources.fingerprint,
            pages: pages.into_iter().map(|(_, page)| page).collect(),
        }
    }

    /// Runs `man -l` with a UTF-8 locale and 1000 columns, so lines do not wrap, and removes
    /// backspace overstrikes. `None` when man fails or prints nothing.
    fn render(path: &Path) -> Option<String> {
        let output = Command::new("man")
            .arg("-l")
            .arg(path)
            .env("LC_ALL", "C.UTF-8")
            .env("MANWIDTH", PAGE_WIDTH)
            .env("MANPAGER", "cat")
            .env("PAGER", "cat")
            .env_remove("MAN_KEEP_FORMATTING")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        if !output.status.success() || output.stdout.is_empty() {
            return None;
        }
        let raw = String::from_utf8_lossy(&output.stdout);
        let mut text = String::with_capacity(raw.len());
        for c in raw.chars() {
            if c == '\u{8}' {
                text.pop();
            } else {
                text.push(c);
            }
        }
        Some(text)
    }

    /// Splits the rendered page into sections (headers start in column 0). NAME gives the
    /// summary, SYNOPSIS and the first DESCRIPTION paragraph the synopsis entry. Every other
    /// section except references, authors and the like gives option entries (tags with an
    /// indented body) and example entries (lines starting with the command).
    fn parse(source: &Source, text: &str) -> Page {
        let lines: Vec<&str> = text.lines().collect();
        let mut sections: Vec<(String, Vec<&str>)> = Vec::new();
        for (index, line) in lines.iter().enumerate() {
            let header = !line.is_empty() && !line.starts_with(' ');
            if header && index > 0 && index + 1 < lines.len() {
                sections.push((line.trim().to_uppercase(), Vec::new()));
            } else if let Some((_, body)) = sections.last_mut() {
                body.push(line);
            }
        }

        let first_paragraph = |body: &[&str]| {
            let mut paragraph = Vec::new();
            for line in body.iter().map(|line| line.trim()) {
                if line.is_empty() {
                    if !paragraph.is_empty() {
                        break;
                    }
                    continue;
                }
                paragraph.push(line);
            }
            paragraph.join(" ")
        };

        let mut summary = String::new();
        let mut synopsis = String::new();
        let mut description = String::new();
        let mut entries = Vec::new();
        for (header, body) in &sections {
            let header = header.as_str();
            if NAME_HEADERS.contains(&header) {
                let name = first_paragraph(body);
                summary = name
                    .split_once(" - ")
                    .map_or(name.clone(), |(_, summary)| summary.to_string());
            } else if SYNOPSIS_HEADERS.contains(&header) {
                synopsis = body
                    .iter()
                    .filter(|line| line.len() - line.trim_start().len() >= 7)
                    .map(|line| line.trim())
                    .find(|line| !line.is_empty())
                    .unwrap_or_default()
                    .to_string();
            } else if SKIPPED_HEADERS.contains(&header) {
                continue;
            } else {
                if DESCRIPTION_HEADERS.contains(&header) {
                    description = first_paragraph(body);
                }
                Self::read_body(&source.name, body, &mut entries);
            }
        }
        entries.insert(
            0,
            Entry {
                kind: Kind::Synopsis,
                line: if synopsis.is_empty() {
                    source.name.clone()
                } else {
                    synopsis
                },
                text: Self::clip(&description),
            },
        );
        let mut seen = HashSet::new();
        entries.retain(|entry| seen.insert((entry.kind, entry.line.clone())));

        Page {
            name: source.name.clone(),
            section: source.section.clone(),
            summary,
            english: source.english,
            entries,
        }
    }

    /// Reads option and example entries from the lines of one section.
    ///
    /// An option is a line starting with `-` or `+` (at least 7 spaces in) followed by lines
    /// indented deeper; its text is the first paragraph of that body. `--help`, `--version`
    /// and `--usage` are left out. A tag that shares its line
    /// with the text (`-c     with -lt ...`) is split at the first run of two spaces.
    ///
    /// An example is a line whose command (after a `$ `/`# ` prompt, in any part of a pipe)
    /// is the page's command; lines ending in `\` are joined. Its text is the last prose
    /// paragraph since the previous example, otherwise the next one after it. Paragraphs under
    /// 20 characters (like "or") are passed over and make the example an alternative of the
    /// one before, which shares its text.
    fn read_body(name: &str, body: &[&str], entries: &mut Vec<Entry>) {
        let indent = |line: &str| line.len() - line.trim_start().len();
        let mut events: Vec<Event> = Vec::new();
        let mut prose = String::new();
        let end_prose = |prose: &mut String, events: &mut Vec<Event>| {
            if !prose.is_empty() {
                events.push(Event::Prose(std::mem::take(prose)));
            }
        };

        let mut index = 0;
        while index < body.len() {
            let line = body[index];
            let trimmed = line.trim();
            let depth = indent(line);
            index += 1;
            if trimmed.is_empty() || depth < 7 {
                end_prose(&mut prose, &mut events);
                continue;
            }

            if trimmed.starts_with('-') || trimmed.starts_with('+') {
                let (tag, inline) = match trimmed.split_once("  ") {
                    Some((tag, rest)) => (tag.trim(), rest.trim()),
                    None => (trimmed, ""),
                };
                let next = body[index..].iter().find(|line| !line.trim().is_empty());
                let deeper = next.is_some_and(|next| indent(next) > depth);
                let generic = GENERIC_OPTIONS
                    .iter()
                    .any(|option| tag.split([',', ' ', '=']).any(|part| part == *option));
                if tag.len() <= MAX_TAG && (deeper || !inline.is_empty()) {
                    end_prose(&mut prose, &mut events);
                    let mut text: Vec<&str> = Vec::new();
                    if !inline.is_empty() {
                        text.push(inline);
                    }
                    while index < body.len() {
                        let next = body[index];
                        if next.trim().is_empty() {
                            if !text.is_empty() {
                                break;
                            }
                        } else if indent(next) <= depth {
                            break;
                        } else {
                            text.push(next.trim());
                        }
                        index += 1;
                    }
                    while index < body.len()
                        && (body[index].trim().is_empty() || indent(body[index]) > depth)
                    {
                        index += 1;
                    }
                    if !generic {
                        entries.push(Entry {
                            kind: Kind::Option,
                            line: tag.to_string(),
                            text: Self::clip(&text.join(" ")),
                        });
                    }
                    continue;
                }
            }

            if Self::is_command(name, trimmed) {
                end_prose(&mut prose, &mut events);
                let mut command = trimmed.to_string();
                while command.ends_with('\\') && index < body.len() {
                    command.pop();
                    command = format!("{} {}", command.trim_end(), body[index].trim());
                    index += 1;
                }
                events.push(Event::Example(Self::strip_prompt(&command).to_string()));
                continue;
            }

            if !prose.is_empty() {
                prose.push(' ');
            }
            prose.push_str(trimmed.trim_start_matches('•').trim());
        }
        end_prose(&mut prose, &mut events);

        for (position, event) in events.iter().enumerate() {
            let Event::Example(line) = event else {
                continue;
            };
            let explains = |text: &&str| text.chars().count() >= MIN_EXPLANATION;
            let mut before = None;
            let mut connected = false;
            for event in events[..position].iter().rev() {
                match event {
                    Event::Prose(text) if explains(&text.as_str()) => {
                        before = Some(text.as_str());
                        break;
                    }
                    Event::Prose(_) => connected = true,
                    Event::Example(_) if connected => connected = false,
                    Event::Example(_) => break,
                }
            }
            let after = || {
                events[position + 1..]
                    .iter()
                    .take_while(|event| matches!(event, Event::Prose(_)))
                    .filter_map(Event::prose)
                    .find(explains)
            };
            let text = before.or_else(after).unwrap_or_default();
            entries.push(Entry {
                kind: Kind::Example,
                line: line.clone(),
                text: Self::clip(text.trim_end_matches(':').trim()),
            });
        }
    }

    /// Checks whether a line is a call of the command: after an optional prompt, one of the
    /// pipe parts starts with the command (or its path, also behind `sudo`) followed by an
    /// argument, and the line does not end like a sentence.
    fn is_command(name: &str, line: &str) -> bool {
        let line = Self::strip_prompt(line);
        if line.ends_with('.') || line.ends_with(':') || line.contains(". ") {
            return false;
        }
        line.split('|').any(|part| {
            let mut words = part.split_whitespace();
            let mut first = words.next().unwrap_or_default();
            if first == "sudo" {
                first = words.next().unwrap_or_default();
            }
            let base = first.rsplit('/').next().unwrap_or_default();
            base == name && words.next().is_some()
        })
    }

    fn strip_prompt(line: &str) -> &str {
        ["$ ", "# ", "% "]
            .iter()
            .find_map(|prompt| line.strip_prefix(prompt))
            .unwrap_or(line)
            .trim()
    }

    /// Cuts the text after `MAX_TEXT` characters at a word boundary.
    fn clip(text: &str) -> String {
        if text.chars().count() <= MAX_TEXT {
            return text.to_string();
        }
        let cut: String = text.chars().take(MAX_TEXT).collect();
        match cut.rsplit_once(' ') {
            Some((head, _)) => format!("{head} …"),
            None => cut,
        }
    }

    /// Splits `sort.1.gz` or `mkfs.ext4.8` into command and section.
    fn page_name(path: &Path) -> Option<(String, String)> {
        let mut file = path.file_name()?.to_str()?;
        if let Some((rest, extension)) = file.rsplit_once('.')
            && COMPRESSIONS.contains(&extension)
        {
            file = rest;
        }
        let (name, section) = file.rsplit_once('.')?;
        (!name.is_empty()).then(|| (name.to_string(), section.to_string()))
    }

    /// Reads the directories from `manpath`, otherwise from the fallback list.
    fn manpath() -> Vec<PathBuf> {
        let output = Command::new("manpath")
            .arg("-q")
            .stderr(Stdio::null())
            .output()
            .ok()
            .filter(|output| output.status.success())
            .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string())
            .filter(|text| !text.is_empty());
        output
            .as_deref()
            .unwrap_or(FALLBACK_MANPATH)
            .split(':')
            .filter(|dir| dir.starts_with('/'))
            .map(PathBuf::from)
            .collect()
    }

    /// Collects the names of all executable files in the absolute `$PATH` directories.
    fn installed() -> HashSet<String> {
        let mut tools = HashSet::new();
        let Some(path) = env::var_os("PATH") else {
            return tools;
        };
        for dir in env::split_paths(&path).filter(|dir| dir.is_absolute()) {
            let Ok(entries) = fs::read_dir(dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let executable = entry
                    .metadata()
                    .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0);
                if executable && let Some(name) = entry.file_name().to_str() {
                    tools.insert(name.to_string());
                }
            }
        }
        tools
    }
}

enum Event {
    Prose(String),
    Example(String),
}

impl Event {
    fn prose(&self) -> Option<&str> {
        match self {
            Event::Prose(text) => Some(text),
            Event::Example(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = "SORT(1)                 User Commands                 SORT(1)

NAME
       sort - sort lines of text files

SYNOPSIS
       sort [OPTION]... [FILE]...

DESCRIPTION
       Write sorted concatenation of all FILE(s) to standard output.

       -f, --ignore-case
              fold lower case to upper case characters

       -n     compare according to string numerical value

       --help display this help and exit

EXAMPLES
       To sort numbers in reverse order:

       $ sort -n -r numbers.txt

       or

       sort -nr \\
           numbers.txt

SEE ALSO
       -x     not an option of sort

GNU coreutils 9.4               April 2024                    SORT(1)
";

    fn page() -> Page {
        let source = Source {
            name: "sort".into(),
            section: "1".into(),
            path: PathBuf::from("/usr/share/man/man1/sort.1.gz"),
            english: true,
        };
        Manual::parse(&source, PAGE)
    }

    #[test]
    fn reads_summary_and_synopsis() {
        let page = page();
        assert_eq!(page.summary, "sort lines of text files");
        assert_eq!(page.entries[0].kind, Kind::Synopsis);
        assert_eq!(page.entries[0].line, "sort [OPTION]... [FILE]...");
        assert_eq!(
            page.entries[0].text,
            "Write sorted concatenation of all FILE(s) to standard output."
        );
    }

    #[test]
    fn reads_options_with_their_text_and_skips_generic_ones() {
        let page = page();
        let options: Vec<(&str, &str)> = page
            .entries
            .iter()
            .filter(|entry| entry.kind == Kind::Option)
            .map(|entry| (entry.line.as_str(), entry.text.as_str()))
            .collect();
        assert_eq!(
            options,
            [
                (
                    "-f, --ignore-case",
                    "fold lower case to upper case characters"
                ),
                ("-n", "compare according to string numerical value"),
            ]
        );
    }

    #[test]
    fn reads_examples_with_the_paragraph_before() {
        let page = page();
        let examples: Vec<(&str, &str)> = page
            .entries
            .iter()
            .filter(|entry| entry.kind == Kind::Example)
            .map(|entry| (entry.line.as_str(), entry.text.as_str()))
            .collect();
        assert_eq!(
            examples,
            [
                ("sort -n -r numbers.txt", "To sort numbers in reverse order"),
                ("sort -nr numbers.txt", "To sort numbers in reverse order"),
            ]
        );
    }

    #[test]
    fn splits_page_file_names() {
        let name = |path: &str| Manual::page_name(Path::new(path));
        assert_eq!(name("/m/sort.1.gz"), Some(("sort".into(), "1".into())));
        assert_eq!(
            name("/m/mkfs.ext4.8"),
            Some(("mkfs.ext4".into(), "8".into()))
        );
        assert_eq!(name("/m/ssh.1ssh.xz"), Some(("ssh".into(), "1ssh".into())));
        assert_eq!(name("/m/README"), None);
    }

    #[test]
    fn recognizes_command_lines() {
        assert!(Manual::is_command(
            "find",
            "$ find /tmp -name core | xargs rm"
        ));
        assert!(Manual::is_command(
            "xargs",
            "find /tmp -print0 | xargs -0 rm"
        ));
        assert!(Manual::is_command("rm", "sudo /bin/rm -rf build"));
        assert!(!Manual::is_command("find", "find is a tool. It searches"));
        assert!(!Manual::is_command("find", "find"));
    }
}
