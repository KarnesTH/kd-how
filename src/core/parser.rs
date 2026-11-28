use std::collections::HashSet;

const SUFFIXES: &[&str] = &["ing", "ern", "ed", "en", "er", "es", "e", "n", "s"];
const MIN_STEM: usize = 3;
const ARCHIVE_EXTENSIONS: &[(&str, &str)] = &[
    ("tar.gz", "tar"),
    ("tar.xz", "tar"),
    ("tar.bz2", "tar"),
    ("tgz", "tar"),
    ("txz", "tar"),
    ("tbz2", "tar"),
    ("tar", "tar"),
    ("zip", "zip"),
    ("7z", "7z"),
    ("gz", "gz"),
];
const FORMAT_WORDS: &[(&str, &str)] = &[
    ("zip", "zip"),
    ("unzip", "zip"),
    ("zippen", "zip"),
    ("zippe", "zip"),
    ("tar", "tar"),
    ("tgz", "tar"),
    ("tarball", "tar"),
    ("tarren", "tar"),
    ("gz", "gz"),
    ("gzip", "gz"),
    ("7z", "7z"),
    ("7zip", "7z"),
];
const SELECTION_WORDS: &[&str] = &[
    "bestimmt",
    "einzeln",
    "nur",
    "ausgewählt",
    "specific",
    "certain",
    "only",
    "single",
    "selected",
];
const TARGET_WORDS: &[&str] = &[
    "ziel",
    "zielordner",
    "zielverzeichnis",
    "nach",
    "woanders",
    "anderen",
    "into",
    "target",
    "destination",
];
const DAY_UNITS: &[(&str, u32)] = &[
    ("tag", 1),
    ("tage", 1),
    ("tagen", 1),
    ("day", 1),
    ("days", 1),
    ("woche", 7),
    ("wochen", 7),
    ("week", 7),
    ("weeks", 7),
    ("monat", 30),
    ("monate", 30),
    ("monaten", 30),
    ("month", 30),
    ("months", 30),
];
const SIZE_UNITS: &[(&str, &str)] = &[
    ("k", "k"),
    ("kb", "k"),
    ("m", "M"),
    ("mb", "M"),
    ("g", "G"),
    ("gb", "G"),
];

#[derive(Debug, Default, PartialEq)]
pub struct Slots {
    pub archives: Vec<String>,
    pub files: Vec<String>,
    pub paths: Vec<String>,
    pub quotes: Vec<String>,
    pub urls: Vec<String>,
    pub days: Option<u32>,
    pub size: Option<String>,
}

#[derive(Debug, PartialEq)]
pub struct Query {
    pub stems: Vec<String>,
    pub features: Vec<String>,
    pub slots: Slots,
}

impl Query {
    /// Returns stems and features together, the token list the classifier works on.
    pub fn tokens(&self) -> Vec<String> {
        self.stems.iter().chain(&self.features).cloned().collect()
    }
}

pub struct Parser {
    stopwords: HashSet<String>,
}

impl Parser {
    /// Creates a parser; the stopwords are stemmed like every other word.
    pub fn new(stopwords: &[String]) -> Self {
        Parser {
            stopwords: stopwords
                .iter()
                .map(|word| Self::stem(&word.to_lowercase()))
                .collect(),
        }
    }

    /// Splits the input into words, keeping quoted parts together, and sorts every word into a
    /// slot (archive name, file name, path, quote, URL, number with unit) or the stem list.
    /// Format, selection and target words and the filled slots become features (`fmt:zip`,
    /// `sel`, `target`, `dur`, `size`, `quote`, `url`).
    pub fn parse(&self, input: &str) -> Query {
        let mut slots = Slots::default();
        let mut words: Vec<String> = Vec::new();
        let mut formats: Vec<&str> = Vec::new();

        let pieces = Self::split(input);
        let mut index = 0;
        while index < pieces.len() {
            let (piece, quoted) = &pieces[index];
            index += 1;
            if *quoted {
                slots.quotes.push(piece.clone());
                continue;
            }
            let token = piece.trim_matches(|c: char| ",;:!?()".contains(c));
            let lower = token.to_lowercase();
            if lower.starts_with("http://") || lower.starts_with("https://") {
                slots.urls.push(token.to_string());
                continue;
            }
            if let Some((format, named)) = Self::archive_format(&lower) {
                formats.push(format);
                if named {
                    slots.archives.push(token.to_string());
                }
                continue;
            }
            if token.contains('/')
                || token.starts_with('~')
                || (token.starts_with('.') && token.len() > 1)
            {
                slots.paths.push(token.to_string());
                continue;
            }
            if Self::is_file_name(token) {
                slots.files.push(token.to_string());
                continue;
            }
            if let Some((number, unit)) = Self::number(&lower) {
                let unit = if unit.is_empty() {
                    pieces
                        .get(index)
                        .map(|(next, _)| {
                            next.trim_matches(|c: char| ",;:!?()".contains(c))
                                .to_lowercase()
                        })
                        .unwrap_or_default()
                } else {
                    unit
                };
                let skip = usize::from(!lower.ends_with(&unit));
                if let Some(factor) = DAY_UNITS
                    .iter()
                    .find(|(name, _)| *name == unit)
                    .map(|(_, factor)| *factor)
                {
                    slots.days = Some(number * factor);
                    index += skip;
                    continue;
                }
                if let Some(letter) = SIZE_UNITS
                    .iter()
                    .find(|(name, _)| *name == unit)
                    .map(|(_, letter)| *letter)
                {
                    slots.size = Some(format!("{number}{letter}"));
                    index += skip;
                    continue;
                }
            }
            words.push(lower);
        }

        let mut features: Vec<String> = Vec::new();
        let mut stems: Vec<String> = Vec::new();
        for word in &words {
            for part in word
                .split(|c: char| !c.is_alphanumeric())
                .filter(|part| part.chars().count() >= 2)
            {
                if let Some((_, format)) = FORMAT_WORDS.iter().find(|(name, _)| *name == part) {
                    formats.push(format);
                }
                let stem = Self::stem(part);
                if SELECTION_WORDS
                    .iter()
                    .any(|selection| stem == Self::stem(selection))
                {
                    features.push("sel".into());
                }
                if TARGET_WORDS.iter().any(|target| stem == Self::stem(target)) {
                    features.push("target".into());
                }
                if !self.stopwords.contains(&stem) {
                    stems.push(stem);
                }
            }
        }
        if formats.contains(&"tar") {
            formats.retain(|format| *format != "gz");
        }
        features.extend(formats.iter().map(|format| format!("fmt:{format}")));
        if slots.paths.len() >= 2 {
            features.push("target".into());
        }
        let flags = [
            (slots.days.is_some(), "dur"),
            (slots.size.is_some(), "size"),
            (!slots.quotes.is_empty(), "quote"),
            (!slots.urls.is_empty(), "url"),
        ];
        features.extend(
            flags
                .iter()
                .filter(|(set, _)| *set)
                .map(|(_, name)| name.to_string()),
        );
        features.sort();
        features.dedup();
        Query {
            stems,
            features,
            slots,
        }
    }

    /// Lowercase word to stem: a trailing `ies` becomes `y`; otherwise the first matching suffix
    /// of `SUFFIXES` is removed as long as one matches and at least 3 characters remain.
    pub fn stem(word: &str) -> String {
        let mut chars: Vec<char> = word.chars().collect();
        if chars.len() > MIN_STEM && chars.ends_with(&['i', 'e', 's']) {
            chars.truncate(chars.len() - 3);
            chars.push('y');
            return chars.into_iter().collect();
        }
        'strip: loop {
            for suffix in SUFFIXES {
                let suffix: Vec<char> = suffix.chars().collect();
                if chars.ends_with(&suffix) && chars.len() - suffix.len() >= MIN_STEM {
                    chars.truncate(chars.len() - suffix.len());
                    continue 'strip;
                }
            }
            break;
        }
        chars.into_iter().collect()
    }

    /// Splits at whitespace; text in double or single quotes stays one piece and is marked as
    /// quoted.
    fn split(input: &str) -> Vec<(String, bool)> {
        let mut pieces = Vec::new();
        let mut current = String::new();
        let mut quote: Option<char> = None;
        for c in input.chars() {
            match quote {
                Some(open) if c == open => {
                    pieces.push((std::mem::take(&mut current), true));
                    quote = None;
                }
                Some(_) => current.push(c),
                None if (c == '"' || c == '\'') && current.is_empty() => quote = Some(c),
                None if c.is_whitespace() => {
                    if !current.is_empty() {
                        pieces.push((std::mem::take(&mut current), false));
                    }
                }
                None => current.push(c),
            }
        }
        if !current.is_empty() {
            pieces.push((current, quote.is_some()));
        }
        pieces
    }

    /// Returns the archive format when the lowercase token is or ends with a known archive
    /// extension (`backup.tar.gz`, `.zip`, `tar.gz`, `zip`), and whether the token names a file,
    /// meaning there is a name before the extension.
    fn archive_format(token: &str) -> Option<(&'static str, bool)> {
        ARCHIVE_EXTENSIONS.iter().find_map(|(extension, format)| {
            let rest = token.strip_suffix(extension)?;
            let name = rest.strip_suffix('.');
            match (rest.is_empty(), name) {
                (true, _) => Some((*format, false)),
                (false, Some(name)) => Some((*format, !name.is_empty())),
                _ => None,
            }
        })
    }

    /// True for `name.ext` with a name and an extension of at least two letters.
    fn is_file_name(token: &str) -> bool {
        match token.rsplit_once('.') {
            Some((name, extension)) => {
                !name.is_empty()
                    && extension.chars().count() >= 2
                    && extension.chars().all(|c| c.is_ascii_alphanumeric())
                    && extension.chars().any(|c| c.is_ascii_alphabetic())
            }
            None => false,
        }
    }

    /// Splits a token like `30`, `100mb` or `2g` into the number and the unit after it.
    fn number(token: &str) -> Option<(u32, String)> {
        let digits: String = token.chars().take_while(char::is_ascii_digit).collect();
        let number = digits.parse().ok()?;
        Some((number, token[digits.len()..].to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parser() -> Parser {
        let stopwords: Vec<String> = ["aus", "einer", "die", "als", "the", "a", "from"]
            .iter()
            .map(|word| word.to_string())
            .collect();
        Parser::new(&stopwords)
    }

    #[test]
    fn reads_format_and_selection_from_the_example() {
        let query = parser().parse("Bestimmte Verzeichnisse aus einer .zip extrahieren");
        assert_eq!(query.features, ["fmt:zip", "sel"]);
        assert_eq!(query.stems, ["bestimmt", "verzeichni", "extrahi"]);
        assert!(query.slots.archives.is_empty());
    }

    #[test]
    fn fills_slots() {
        let query = parser().parse(
            "entpacke backup.tar.gz nach ~/projekte und lösche \"*.tmp\" älter als 2 wochen",
        );
        assert_eq!(query.slots.archives, ["backup.tar.gz"]);
        assert_eq!(query.slots.paths, ["~/projekte"]);
        assert_eq!(query.slots.quotes, ["*.tmp"]);
        assert_eq!(query.slots.days, Some(14));
        assert!(query.features.contains(&"fmt:tar".to_string()));
        assert!(!query.features.contains(&"fmt:gz".to_string()));
        assert!(query.features.contains(&"target".to_string()));
        assert!(query.features.contains(&"dur".to_string()));
    }

    #[test]
    fn reads_sizes_urls_and_files() {
        let query =
            parser().parse("dateien größer als 100 mb, notes.txt und https://example.com/a.zip");
        assert_eq!(query.slots.size.as_deref(), Some("100M"));
        assert_eq!(query.slots.files, ["notes.txt"]);
        assert_eq!(query.slots.urls, ["https://example.com/a.zip"]);
        assert_eq!(
            parser().parse("größer als 2g").slots.size.as_deref(),
            Some("2G")
        );
        assert_eq!(parser().parse("älter als 30 tage").slots.days, Some(30));
        assert_eq!(parser().parse("older than 30days").slots.days, Some(30));
        assert_eq!(parser().parse("7z entpacken").features, ["fmt:7z"]);
    }

    #[test]
    fn stems_meet_across_inflections() {
        for (words, stem) in [
            (&["datei", "dateien"][..], "datei"),
            (&["verzeichnis", "verzeichnisse"][..], "verzeichni"),
            (&["extrahieren", "extrahiere"][..], "extrahi"),
            (&["directory", "directories"][..], "directory"),
            (&["delete", "deleted", "deleting"][..], "delet"),
        ] {
            for word in words {
                assert_eq!(Parser::stem(word), stem, "{word}");
            }
        }
    }
}