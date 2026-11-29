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

const PARSER_VERSION: u32 = 4;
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
const TEXT_INDENT: usize = 4;
const OPTION_WORDS: &[&str] = &["OPTION", "OPTIONS", "OPTIONEN"];
const EXPRESSION_WORDS: &[&str] = &["expression", "ausdruck"];
const PATH_HINTS: &[&str] = &[
    "file", "datei", "dir", "verz", "path", "pfad", "quell", "source", "ziel", "dest", "target",
    "archiv", "start", "url", "link", "input", "eingabe", "output", "ausgabe", "device", "gerät",
];
const TEXT_HINTS: &[&str] = &[
    "muster",
    "pattern",
    "text",
    "string",
    "regex",
    "zeichenkette",
];
const SAFE_CHARACTERS: &str = "._-/~*+:@=,%";
const MAX_TEXT: usize = 1200;
const MAX_CONTEXT: usize = 4000;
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
    #[serde(default)]
    pub context: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Page {
    pub name: String,
    pub section: String,
    pub summary: String,
    pub english: bool,
    #[serde(default)]
    pub own: bool,
    pub entries: Vec<Entry>,
}

pub struct CommandLine {
    pub line: String,
    pub placeholders: Vec<String>,
}

impl Page {
    /// Builds a command line for an entry. An example is returned as it is. Otherwise it is the
    /// command with the parts of its synopsis: operands without brackets and `…`
    /// (`[DATEI]…` gives `DATEI`), options and alternatives left out. An option entry adds its
    /// first form with its argument (`-t, --target-directory=DIR` gives `-t DIR`, optional
    /// parts in brackets are dropped) where the synopsis has `[OPTION]`, otherwise in place of
    /// an `expression`/`Ausdruck` operand (find), otherwise right after the command. The
    /// operands, then the option argument, are filled in order: placeholders named like a file,
    /// directory or path take the `paths`, those named like a pattern or text take the
    /// `texts`, others stay. Values are quoted for the shell when needed. The placeholders
    /// left are returned with the line.
    pub fn command(&self, entry: &Entry, paths: &[String], texts: &[String]) -> CommandLine {
        if entry.kind == Kind::Example {
            return CommandLine {
                line: entry.line.clone(),
                placeholders: Vec::new(),
            };
        }
        let synopsis = self
            .entries
            .iter()
            .find(|entry| entry.kind == Kind::Synopsis)
            .map(|entry| entry.line.as_str())
            .unwrap_or_default();
        let mut parts = Self::synopsis_parts(&self.name, synopsis);
        if entry.kind == Kind::Option {
            let (flag, argument) = Self::option(&entry.line);
            let mut option = vec![Part::Fixed(flag)];
            option.extend(argument.map(Part::Argument));
            let slot = parts
                .iter()
                .position(|part| matches!(part, Part::Options))
                .or_else(|| {
                    parts.iter().position(|part| {
                        matches!(part, Part::Placeholder(word)
                            if EXPRESSION_WORDS.contains(&word.to_lowercase().as_str()))
                    })
                });
            match slot {
                Some(index) => {
                    parts.splice(index..=index, option);
                }
                None => {
                    parts.splice(0..0, option);
                }
            }
        }

        let mut paths = paths.iter();
        let mut texts = texts.iter();
        let mut fill = |word: &str| {
            let lower = word.to_lowercase();
            let value = if PATH_HINTS.iter().any(|hint| lower.contains(hint)) {
                paths.next()
            } else if TEXT_HINTS.iter().any(|hint| lower.contains(hint)) {
                texts.next()
            } else {
                None
            };
            value.map(|value| Part::Fixed(quote(value)))
        };
        for part in parts.iter_mut() {
            if let Part::Placeholder(word) = part
                && let Some(filled) = fill(word)
            {
                *part = filled;
            }
        }
        for part in parts.iter_mut() {
            if let Part::Argument(word) = part
                && let Some(filled) = fill(word)
            {
                *part = filled;
            }
        }
        let mut line = vec![self.name.clone()];
        let mut placeholders = Vec::new();
        for part in parts {
            match part {
                Part::Fixed(text) => line.push(text),
                Part::Placeholder(text) | Part::Argument(text) => {
                    if !placeholders.contains(&text) {
                        placeholders.push(text.clone());
                    }
                    line.push(text);
                }
                Part::Options => {}
            }
        }
        CommandLine {
            line: line.join(" "),
            placeholders,
        }
    }

    /// Splits an option tag into its first flag and its argument; a short flag (`-t`) takes the
    /// argument of a later form (`--target-directory=DIR`).
    fn option(tag: &str) -> (String, Option<String>) {
        let forms: Vec<String> = tag.split([',', ';']).map(strip_optional).collect();
        let split = |form: &str| -> (String, String) {
            match form.find([' ', '=']) {
                Some(position) => (
                    form[..position].to_string(),
                    form[position + 1..].trim().to_string(),
                ),
                None => (form.to_string(), String::new()),
            }
        };
        let (flag, mut argument) = split(forms.first().map_or(tag, String::as_str));
        let short = flag.chars().count() == 2;
        if argument.is_empty() && short {
            argument = forms
                .iter()
                .skip(1)
                .map(|form| split(form).1)
                .find(|argument| !argument.is_empty())
                .unwrap_or_default();
        }
        let usable = !argument.is_empty()
            && !argument.contains(['{', '|', '<'])
            && !argument.starts_with('-');
        (flag, usable.then_some(argument))
    }

    /// Parts of the synopsis line after the command (or after the first word when the page
    /// describes its command under another name): `[OPTION]`-like words mark where options
    /// go, words outside brackets or alone in brackets are operands; options, `…`/`...` and
    /// alternatives are left out.
    fn synopsis_parts(name: &str, synopsis: &str) -> Vec<Part> {
        let words = Self::words(synopsis);
        let start = words
            .iter()
            .position(|word| word == name)
            .map_or(1, |index| index + 1);
        let mut parts = Vec::new();
        for word in &words[start..] {
            Self::read_word(word, &mut parts);
        }
        parts
    }

    /// Splits at whitespace outside brackets, braces and parentheses.
    fn words(text: &str) -> Vec<String> {
        let mut words = Vec::new();
        let mut current = String::new();
        let mut depth = 0i32;
        for c in text.chars() {
            match c {
                '[' | '{' | '(' => depth += 1,
                ']' | '}' | ')' => depth -= 1,
                _ => {}
            }
            if c.is_whitespace() && depth <= 0 {
                if !current.is_empty() {
                    words.push(std::mem::take(&mut current));
                }
            } else {
                current.push(c);
            }
        }
        if !current.is_empty() {
            words.push(current);
        }
        words
    }

    /// Reads one synopsis word: a group in brackets is read word by word unless it starts with
    /// an option (`[-b path]`), optional suffixes are dropped (`file[.zip]`), `[OPTION]`-like
    /// words mark where options go and plain words (also in `<>`) are operands.
    fn read_word(word: &str, parts: &mut Vec<Part>) {
        let word = word.trim_end_matches(['…', '.']).trim();
        if let Some(inner) = word
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'))
        {
            let inner = inner.trim();
            if !inner.starts_with('-') {
                for word in Self::words(inner) {
                    Self::read_word(&word, parts);
                }
            }
            return;
        }
        let word = strip_optional(word);
        let word = word.trim_end_matches(['…', '.']);
        let bare = word
            .strip_prefix('<')
            .and_then(|rest| rest.strip_suffix('>'))
            .unwrap_or(word);
        let plain = !bare.is_empty()
            && bare
                .chars()
                .all(|c| c.is_alphanumeric() || c == '_' || c == '-')
            && !bare.starts_with('-');
        if plain && bare != word {
            parts.push(Part::Placeholder(word.to_string()));
            return;
        }
        let plain = !word.is_empty()
            && word
                .chars()
                .all(|c| c.is_alphanumeric() || c == '_' || c == '-')
            && !word.starts_with('-');
        if !plain {
            return;
        }
        if OPTION_WORDS.contains(&word.to_uppercase().as_str()) {
            if !parts.iter().any(|part| matches!(part, Part::Options)) {
                parts.push(Part::Options);
            }
        } else {
            parts.push(Part::Placeholder(word.to_string()));
        }
    }
}

enum Part {
    Fixed(String),
    Placeholder(String),
    Argument(String),
    Options,
}

/// Removes optional parts in brackets: `--follow[=HOW]` gives `--follow`, `[-]K` gives `K`.
fn strip_optional(text: &str) -> String {
    let mut result = String::new();
    let mut depth = 0;
    for c in text.chars() {
        match c {
            '[' => depth += 1,
            ']' if depth > 0 => depth -= 1,
            _ if depth == 0 => result.push(c),
            _ => {}
        }
    }
    result.trim().to_string()
}

/// Puts a value in single quotes unless it only has letters, digits and `._-/~*+:@=,%`.
fn quote(value: &str) -> String {
    let safe = !value.is_empty()
        && value
            .chars()
            .all(|c| c.is_alphanumeric() || SAFE_CHARACTERS.contains(c));
    if safe {
        value.to_string()
    } else {
        format!("'{}'", value.replace('\'', "'\\''"))
    }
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
    /// command keeps the first page found. The fingerprint hashes the parser version and path,
    /// size and modification time of every chosen page.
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

        let mut state = PARSER_VERSION.to_le_bytes().to_vec();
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
    /// summary, SYNOPSIS and the first DESCRIPTION paragraph the synopsis entry, the whole
    /// DESCRIPTION (up to 4000 characters, one paragraph per line) its context. Every other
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
        let mut context = String::new();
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
                    .filter(|line| line.len() - line.trim_start().len() >= TEXT_INDENT)
                    .map(|line| line.trim())
                    .find(|line| !line.is_empty())
                    .unwrap_or_default()
                    .to_string();
            } else if SKIPPED_HEADERS.contains(&header) {
                continue;
            } else {
                if DESCRIPTION_HEADERS.contains(&header) {
                    description = first_paragraph(body);
                    context = body
                        .split(|line| line.trim().is_empty())
                        .map(|lines| {
                            lines
                                .iter()
                                .map(|line| line.trim())
                                .collect::<Vec<_>>()
                                .join(" ")
                        })
                        .filter(|paragraph| !paragraph.is_empty())
                        .collect::<Vec<_>>()
                        .join("\n");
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
                context: Self::clip_to(&context, MAX_CONTEXT),
            },
        );
        let mut seen = HashSet::new();
        entries.retain(|entry| seen.insert((entry.kind, entry.line.clone())));

        Page {
            name: source.name.clone(),
            section: source.section.clone(),
            summary,
            english: source.english,
            own: false,
            entries,
        }
    }

    /// Reads option and example entries from the lines of one section.
    ///
    /// Lines indented less than 4 spaces (subsection headers) end a paragraph. An option is a
    /// line starting with `-` or `+` followed by lines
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
            if trimmed.is_empty() || depth < TEXT_INDENT {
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
                            context: String::new(),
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
                context: String::new(),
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
        Self::clip_to(text, MAX_TEXT)
    }

    /// Cuts the text after `limit` characters at a word boundary.
    fn clip_to(text: &str, limit: usize) -> String {
        if text.chars().count() <= limit {
            return text.to_string();
        }
        let cut: String = text.chars().take(limit).collect();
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
    pub fn installed() -> HashSet<String> {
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
    fn builds_command_lines_from_synopsis_and_options() {
        let mut page = page();
        page.entries[0].line = "rm [OPTION]… DATEI…".into();
        page.name = "rm".into();
        let option = |line: &str| Entry {
            kind: Kind::Option,
            line: line.into(),
            text: String::new(),
            context: String::new(),
        };
        let synopsis = page.entries[0].clone();
        assert_eq!(page.command(&synopsis, &[], &[]).line, "rm DATEI");
        assert_eq!(page.command(&synopsis, &[], &[]).placeholders, ["DATEI"]);
        assert_eq!(
            page.command(&option("-r, -R, --recursive"), &[], &[]).line,
            "rm -r DATEI"
        );
        assert_eq!(
            page.command(&option("-r, -R, --recursive"), &["/tmp/alt".into()], &[])
                .line,
            "rm -r /tmp/alt"
        );
        assert_eq!(
            page.command(
                &option("-t, --target-directory=VERZ"),
                &["a".into(), "b".into()],
                &[]
            )
            .line,
            "rm -t b a"
        );
        assert_eq!(
            page.command(&option("--follow[={Name|Deskriptor}]"), &[], &[])
                .line,
            "rm --follow DATEI"
        );
        assert_eq!(
            page.command(&option("-n, --lines=[-]K"), &["x".into()], &[])
                .line,
            "rm -n K x"
        );
        assert_eq!(
            page.command(&synopsis, &["mein file; rm x".into()], &[])
                .line,
            "rm 'mein file; rm x'"
        );
    }

    #[test]
    fn places_options_where_the_synopsis_wants_them() {
        let page = |name: &str, synopsis: &str| Page {
            name: name.into(),
            section: "1".into(),
            summary: String::new(),
            english: false,
            own: false,
            entries: vec![Entry {
                kind: Kind::Synopsis,
                line: synopsis.into(),
                text: String::new(),
                context: String::new(),
            }],
        };
        let option = |line: &str| Entry {
            kind: Kind::Option,
            line: line.into(),
            text: String::new(),
            context: String::new(),
        };
        let find = page(
            "find",
            "find [-H] [-L] [-P] [-D Optionen] [Startpunkt …] [Ausdruck]",
        );
        assert_eq!(
            find.command(&option("-mtime n"), &["/var/log".into()], &[])
                .line,
            "find /var/log -mtime n"
        );
        let tar = page("tar", "tar {A|c|t|x}[GnS] [ARG …]");
        assert_eq!(
            tar.command(&option("-x, --extract"), &[], &[]).line,
            "tar -x ARG"
        );
        let zip = page(
            "zip",
            "zip [-aAB] [--longoption ...] [-b path] [zipfile [file ...]] [-xi list]",
        );
        assert_eq!(
            zip.command(&option("-x files, --exclude files"), &["a.zip".into()], &[])
                .line,
            "zip -x files a.zip file"
        );
        let unzip = page(
            "unzip",
            "unzip [-Z] [-cfl[abj]] file[.zip] [file(s) ...] [-d exdir]",
        );
        assert_eq!(unzip.command(&option("-l"), &[], &[]).line, "unzip -l file");
        let kill = page("kill", "kill [Optionen] <Prozesskennung> […]");
        assert_eq!(
            kill.command(&option("-9"), &[], &[]).line,
            "kill -9 <Prozesskennung>"
        );
        let swapoff = page("swapoff", "swapon [options] [specialfile...]");
        assert_eq!(
            swapoff.command(&option("-a, --all"), &[], &[]).line,
            "swapoff -a specialfile"
        );
        let tail = page("tail", "tail [OPTION]… [DATEI]…");
        assert_eq!(
            tail.command(
                &option("-n, --lines=[+]K"),
                &["/var/log/syslog".into()],
                &[]
            )
            .line,
            "tail -n K /var/log/syslog"
        );
        let last = page("last", "last [options] [username...]");
        assert_eq!(
            last.command(&option("-number; -n, --limit number"), &["/x".into()], &[])
                .line,
            "last -number username"
        );
        let grep = page("grep", "grep [OPTION…] MUSTER [DATEI…]");
        assert_eq!(
            grep.command(
                &option("-r, --recursive"),
                &["/etc".into()],
                &["root".into()]
            )
            .line,
            "grep -r root /etc"
        );
        let cp = page("cp", "cp [OPTION]… [-T] QUELLE ZIEL");
        assert_eq!(
            cp.command(&option("-r, --recursive"), &["a".into(), "b".into()], &[])
                .line,
            "cp -r a b"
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
