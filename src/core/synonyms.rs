use std::collections::{HashMap, HashSet};
use std::fs;

use crate::core::tokenizer::Tokenizer;
use crate::system::dirs::Dirs;

const SHIPPED: &[(&str, &str)] = &[
    ("en.syn", include_str!("../../synonyms/en.syn")),
    ("de.syn", include_str!("../../synonyms/de.syn")),
];

enum Part {
    None,
    Stopwords,
    Terms,
}

pub struct Synonyms {
    stopwords: HashSet<String>,
    terms: HashMap<String, Vec<String>>,
}

impl Synonyms {
    /// Parses the shipped `en.syn` and `de.syn`, then merges the files with the same names from
    /// `<data>/synonyms/` on top when they exist and are readable.
    pub fn load() -> Self {
        let mut synonyms = Self::shipped();
        if let Ok(data) = Dirs::data() {
            for (name, _) in SHIPPED {
                if let Ok(text) = fs::read_to_string(data.join("synonyms").join(name)) {
                    synonyms.merge(&text);
                }
            }
        }
        synonyms
    }

    /// Parses only the shipped files.
    pub fn shipped() -> Self {
        let mut synonyms = Synonyms {
            stopwords: HashSet::new(),
            terms: HashMap::new(),
        };
        for (_, text) in SHIPPED {
            synonyms.merge(text);
        }
        synonyms
    }

    /// True when the normalized term is a stopword.
    pub fn is_stopword(&self, term: &str) -> bool {
        self.stopwords.contains(term)
    }

    /// Returns the normalized expansions of a normalized term, empty when it has none.
    pub fn expand(&self, term: &str) -> &[String] {
        self.terms.get(term).map_or(&[], Vec::as_slice)
    }

    /// Reads `[stopwords]` and `[terms]` sections. Stopwords are whitespace separated, term lines
    /// are `key = value value ...`. Keys, values and stopwords are normalized with the tokenizer;
    /// every token of a key gets the values. Values of an existing key are extended without
    /// duplicates. Empty lines, `#` comments, unknown sections and lines without `=` in
    /// `[terms]` are skipped.
    fn merge(&mut self, text: &str) {
        let mut part = Part::None;
        for line in text.lines().map(str::trim) {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            match line {
                "[stopwords]" => part = Part::Stopwords,
                "[terms]" => part = Part::Terms,
                _ if line.starts_with('[') => part = Part::None,
                _ => match part {
                    Part::Stopwords => self.stopwords.extend(Tokenizer::terms(line)),
                    Part::Terms => {
                        let Some((key, values)) = line.split_once('=') else {
                            continue;
                        };
                        let values = Tokenizer::terms(values);
                        for key in Tokenizer::terms(key) {
                            let entry = self.terms.entry(key.clone()).or_default();
                            for value in &values {
                                if *value != key && !entry.contains(value) {
                                    entry.push(value.clone());
                                }
                            }
                        }
                    }
                    Part::None => {}
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shipped_files_cover_german_inflections() {
        let synonyms = Synonyms::shipped();
        for word in ["löschen", "lösche"] {
            let stem = Tokenizer::stem(word);
            assert!(
                synonyms.expand(&stem).contains(&"delet".to_string()),
                "{word}"
            );
        }
        let stem = Tokenizer::stem("ordnern");
        assert!(synonyms.expand(&stem).contains(&"directory".to_string()));
        assert!(synonyms.is_stopword(&Tokenizer::stem("möchte")));
        assert!(synonyms.is_stopword("the"));
        assert!(!synonyms.is_stopword(&Tokenizer::stem("datei")));
    }

    #[test]
    fn merge_extends_without_duplicates_and_skips_noise() {
        let mut synonyms = Synonyms {
            stopwords: HashSet::new(),
            terms: HashMap::new(),
        };
        synonyms.merge(
            "# comment\n[terms]\nfolder = directory\nno equals sign\n[other]\nx = y\n\
             [terms]\nfolders = directory dir folder\n[stopwords]\nthe  a\n",
        );
        assert_eq!(synonyms.expand("fold"), ["directory", "dir"]);
        assert!(synonyms.expand("x").is_empty());
        assert!(synonyms.is_stopword("the"));
        assert!(!synonyms.is_stopword("a"));
    }
}
