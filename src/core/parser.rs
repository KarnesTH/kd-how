use std::collections::HashSet;

const SUFFIXES: &[&str] = &["ing", "ern", "ed", "en", "er", "es", "e", "n", "s"];
const MIN_STEM: usize = 3;
const MIN_WORD: usize = 2;
const SIMILAR_WORD: f32 = 0.5;
const MIN_TYPO: usize = 4;
const MIN_COMPOUND: usize = 8;
const MIN_FIRST_PART: usize = 4;
const MIN_LAST_PART: usize = 3;
const JOINTS: &[&str] = &["", "s", "e", "es", "en", "n"];

pub struct Question {
    pub native: Vec<String>,
    pub english: Vec<String>,
    pub concepts: Vec<Vec<String>>,
    pub paths: Vec<String>,
    pub texts: Vec<String>,
}

pub struct Parser {
    stopwords: HashSet<String>,
    translations: Vec<(String, Vec<String>)>,
}

impl Parser {
    /// Stems the stopwords and both sides of the translations (German word to English words).
    pub fn new(stopwords: &[String], translations: &[(String, Vec<String>)]) -> Self {
        Parser {
            stopwords: stopwords
                .iter()
                .map(|word| Self::stem(&Self::normalize(word)))
                .collect(),
            translations: translations
                .iter()
                .map(|(word, english)| {
                    (
                        Self::stem(&Self::normalize(word)),
                        english
                            .iter()
                            .map(|word| Self::stem(&Self::normalize(word)))
                            .collect(),
                    )
                })
                .collect(),
        }
    }

    /// Reads a question. Quoted text, and paths, `~` names, URLs and file names (`name.ext`)
    /// are its values for the command line. Tokens: quoted text, paths, `~` names and URLs are
    /// skipped, file names give only their extension, the rest
    /// becomes the native stems without stopwords. The English tokens are the native stems
    /// plus, for every stem that matches a translation exactly or as a typo (see `similar`),
    /// its English stems. Each native stem with its translations forms one concept.
    pub fn question(&self, input: &str) -> Question {
        let mut words = String::new();
        let mut paths = Vec::new();
        let mut texts = Vec::new();
        for (piece, quoted) in Self::split(input) {
            let lower = piece.to_lowercase();
            let skipped = quoted
                || piece.contains('/')
                || piece.starts_with('~')
                || lower.starts_with("http:")
                || lower.starts_with("https:");
            let file = Self::is_file_name(&piece);
            if quoted {
                texts.push(piece.clone());
            } else if skipped || file {
                paths.push(piece.trim_end_matches([',', ';', '?', '!']).to_string());
            }
            if file && !skipped {
                if let Some((_, extension)) = piece.rsplit_once('.') {
                    words.push_str(extension);
                    words.push(' ');
                }
            } else if !skipped {
                words.push_str(&piece);
                words.push(' ');
            }
        }
        let native = self.text(&words);
        let mut english = native.clone();
        let mut concepts = Vec::new();
        for token in &native {
            let mut concept = vec![token.clone()];
            let exact = self.translations.iter().find(|(word, _)| word == token);
            let close = || {
                self.translations
                    .iter()
                    .find(|(word, _)| similar(word, token))
            };
            if let Some((_, words)) = exact.or_else(close) {
                for word in words {
                    if !english.contains(word) {
                        english.push(word.clone());
                    }
                    concept.push(word.clone());
                }
            }
            if !concepts.contains(&concept) {
                concepts.push(concept);
            }
        }
        Question {
            native,
            english,
            concepts,
            paths,
            texts,
        }
    }

    /// Tokens of a text: lowercase words of at least two characters (letters and digits, not
    /// only digits), stemmed, without stopwords.
    pub fn text(&self, text: &str) -> Vec<String> {
        Self::normalize(text)
            .split(|c: char| !c.is_alphanumeric())
            .filter(|word| {
                word.chars().count() >= MIN_WORD && !word.chars().all(|c| c.is_ascii_digit())
            })
            .map(Self::stem)
            .filter(|stem| !self.stopwords.contains(stem))
            .collect()
    }

    /// Lowercase word to stem: a trailing `ies` becomes `y`; otherwise the first matching suffix
    /// of `SUFFIXES` (longer ones first) is removed once when at least 3 characters remain.
    pub fn stem(word: &str) -> String {
        let mut chars: Vec<char> = word.chars().collect();
        if chars.len() > MIN_STEM && chars.ends_with(&['i', 'e', 's']) {
            chars.truncate(chars.len() - 3);
            chars.push('y');
            return chars.into_iter().collect();
        }
        for suffix in SUFFIXES {
            let suffix: Vec<char> = suffix.chars().collect();
            if chars.ends_with(&suffix) && chars.len() - suffix.len() >= MIN_STEM {
                chars.truncate(chars.len() - suffix.len());
                break;
            }
        }
        chars.into_iter().collect()
    }

    /// A file name has a dot with a letter or digit on both sides (`backup.tar.gz`, `a.txt`).
    fn is_file_name(piece: &str) -> bool {
        let chars: Vec<char> = piece.chars().collect();
        chars.windows(3).any(|window| {
            window[1] == '.' && window[0].is_alphanumeric() && window[2].is_alphanumeric()
        })
    }

    /// Lowercases the text and writes `ß` as `ss` and `ä`, `ö`, `ü` as `ae`, `oe`, `ue`, so
    /// words typed without umlauts still match.
    fn normalize(text: &str) -> String {
        text.to_lowercase()
            .replace('ß', "ss")
            .replace('ä', "ae")
            .replace('ö', "oe")
            .replace('ü', "ue")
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
}

/// Splits a compound (at least 8 characters) into stems of the vocabulary: a first part of at
/// least 4 characters whose stem is known, then, after an optional joint (`s`, `e`, `es`, `en`,
/// `n`), a rest of at least 3 characters whose stem is known or that splits again. Longer first
/// parts are tried first; no split gives an empty list.
pub fn split_compound(word: &str, vocabulary: &HashSet<String>) -> Vec<String> {
    let chars: Vec<char> = word.chars().collect();
    if chars.len() < MIN_COMPOUND {
        return Vec::new();
    }
    split_rest(&chars, vocabulary)
}

fn split_rest(chars: &[char], vocabulary: &HashSet<String>) -> Vec<String> {
    for cut in (MIN_FIRST_PART..=chars.len().saturating_sub(MIN_LAST_PART)).rev() {
        let first = Parser::stem(&chars[..cut].iter().collect::<String>());
        if !vocabulary.contains(&first) {
            continue;
        }
        for joint in JOINTS {
            let joint: Vec<char> = joint.chars().collect();
            let Some(rest) = chars[cut..].strip_prefix(joint.as_slice()) else {
                continue;
            };
            if rest.len() < MIN_LAST_PART {
                continue;
            }
            let last = Parser::stem(&rest.iter().collect::<String>());
            if vocabulary.contains(&last) {
                return vec![first, last];
            }
            let parts = split_rest(rest, vocabulary);
            if !parts.is_empty() {
                return std::iter::once(first).chain(parts).collect();
            }
        }
    }
    Vec::new()
}

/// Checks whether two words are the same or one is a typo of the other: one edit (insert,
/// delete, replace or swap of neighbours) apart when both have at least four characters, or a
/// trigram Jaccard similarity of at least 0.5.
pub fn similar(a: &str, b: &str) -> bool {
    a == b
        || (a.chars().count() >= MIN_TYPO && b.chars().count() >= MIN_TYPO && distance(a, b) <= 1)
        || similarity(a, b) >= SIMILAR_WORD
}

/// Optimal string alignment distance: inserts, deletes, replacements and swaps of neighbours.
fn distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut rows = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in rows.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in rows[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut best = (rows[i - 1][j] + 1)
                .min(rows[i][j - 1] + 1)
                .min(rows[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                best = best.min(rows[i - 2][j - 2] + 1);
            }
            rows[i][j] = best;
        }
    }
    rows[a.len()][b.len()]
}

/// Jaccard similarity of the character trigrams of `^a$` and `^b$`.
fn similarity(a: &str, b: &str) -> f32 {
    let trigrams = |word: &str| -> HashSet<String> {
        let chars: Vec<char> = format!("^{word}$").chars().collect();
        chars
            .windows(3)
            .map(|window| window.iter().collect())
            .collect()
    };
    let (a, b) = (trigrams(a), trigrams(b));
    let union = a.union(&b).count();
    if union == 0 {
        return 0.0;
    }
    a.intersection(&b).count() as f32 / union as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parser() -> Parser {
        let stopwords: Vec<String> = ["die", "von", "the", "of"]
            .iter()
            .map(|word| word.to_string())
            .collect();
        let translations = vec![
            ("sortieren".to_string(), vec!["sort".to_string()]),
            ("datei".to_string(), vec!["file".to_string()]),
        ];
        Parser::new(&stopwords, &translations)
    }

    #[test]
    fn stems_meet_across_inflections() {
        assert_eq!(Parser::stem("sorted"), Parser::stem("sorting"));
        assert_eq!(Parser::stem("dateien"), Parser::stem("datei"));
        assert_eq!(Parser::stem("sortieren"), Parser::stem("sortierer"));
        let parser = parser();
        assert_eq!(parser.text("löschen"), parser.text("loeschen"));
        assert_eq!(Parser::stem("directories"), "directory");
    }

    #[test]
    fn adds_translations_also_for_inflected_words() {
        let question = parser().question("die Dateien sortiert");
        assert_eq!(question.native, ["datei", "sortiert"]);
        assert!(question.english.contains(&"sort".to_string()));
        assert!(question.english.contains(&"fil".to_string()));
        assert_eq!(question.concepts[0], ["datei", "fil"]);
    }

    #[test]
    fn skips_paths_quotes_and_urls() {
        let question =
            parser().question("sortieren /var/log \"zwei worte\" https://example.com ~/x");
        assert_eq!(question.native, ["sortier"]);
        assert_eq!(question.paths, ["/var/log", "https://example.com", "~/x"]);
        assert_eq!(question.texts, ["zwei worte"]);
        assert_eq!(question.english, ["sortier", "sort"]);
        let file = parser().question("backup.zip, entpacken");
        assert_eq!(file.paths, ["backup.zip"]);
        assert_eq!(file.native, ["zip", "entpack"]);
    }

    #[test]
    fn splits_compounds_into_known_words() {
        let vocabulary: HashSet<String> = ["datei", "modu", "bit", "speich", "platz", "dienst"]
            .iter()
            .map(|word| word.to_string())
            .collect();
        assert_eq!(
            split_compound("dateimodusbit", &vocabulary),
            ["datei", "modu", "bit"]
        );
        assert_eq!(
            split_compound("speicherplatz", &vocabulary),
            ["speich", "platz"]
        );
        assert!(split_compound("dienstag", &vocabulary).is_empty());
    }

    #[test]
    fn tells_typos_from_other_words() {
        assert!(similar("datei", "datie"));
        assert!(similar("extrahi", "extrachi"));
        assert!(!similar("datei", "zeile"));
        assert!(!similar("tar", "tr"));
    }

    #[test]
    fn reads_option_tags_as_words() {
        assert_eq!(parser().text("-f, --ignore-case"), ["ignor", "cas"]);
    }
}
