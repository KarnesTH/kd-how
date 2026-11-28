use std::collections::{HashMap, HashSet};

use crate::core::command::Source;
use crate::core::danger::Danger;
use crate::core::entry::EntryKind;
use crate::core::examples::Example;
use crate::core::index::Index;
use crate::core::synonyms::Synonyms;
use crate::core::tokenizer::Tokenizer;

const K1: f32 = 1.2;
const B: f32 = 0.75;
const BOOST_OWN: f32 = 1.5;
const BOOST_EXAMPLE: f32 = 1.3;
const BOOST_OPTION: f32 = 1.0;
const BOOST_SUMMARY: f32 = 1.2;
const NAME_BONUS: f32 = 2.0;
const OTHERS_WEIGHT: f32 = 0.3;
const OTHERS_COUNTED: usize = 2;
const HITS_PER_COMMAND: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HitKind {
    Own,
    Example,
    Option,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub kind: HitKind,
    pub text: String,
    pub description: String,
    pub dangerous: bool,
    pub score: f32,
}

#[derive(Debug, PartialEq)]
pub struct CommandResult {
    pub name: String,
    pub documented: bool,
    pub summary: String,
    pub synopsis: Option<String>,
    pub hits: Vec<Hit>,
    pub score: f32,
}

#[derive(Debug, PartialEq)]
pub struct SearchResult {
    pub commands: Vec<CommandResult>,
    pub terms: Vec<String>,
}

#[derive(Default)]
struct Group {
    documented: bool,
    summary: String,
    synopsis: Option<String>,
    scores: Vec<f32>,
    hits: Vec<Hit>,
    named: bool,
}

pub struct Search<'a> {
    index: &'a Index,
    synonyms: &'a Synonyms,
    examples: &'a [Example],
}

impl<'a> Search<'a> {
    pub fn new(index: &'a Index, synonyms: &'a Synonyms, examples: &'a [Example]) -> Self {
        Search {
            index,
            synonyms,
            examples,
        }
    }

    /// Normalizes the query, scores index entries and own examples with BM25, groups them by
    /// command and returns the best `limit` commands. With `only` just entries of that command
    /// are scored. A command scores its best entry plus 0.3 times its next two entries,
    /// plus 2.0 when a word of the query itself (not a synonym) equals the stemmed command name.
    /// Commands without man page only appear when a query word names them. Each command carries its top
    /// 3 non summary hits by score, and its first synopsis line when none of them is an example.
    pub fn run(&self, query: &str, limit: usize, only: Option<&str>) -> SearchResult {
        let (terms, words) = self.terms(query);
        let own_terms: Vec<Vec<String>> = self
            .examples
            .iter()
            .map(|example| {
                Tokenizer::terms(&format!(
                    "{} {} {} {}",
                    example.command,
                    example.line,
                    example.description,
                    example.tags.join(" ")
                ))
            })
            .collect();
        let documents = (self.index.entries.len() + self.examples.len()) as f32;
        let average = self.index.avg_entry_len().max(1.0);

        let mut groups: HashMap<String, Group> = HashMap::new();
        let mut entry_scores: HashMap<u32, f32> = HashMap::new();
        for term in &terms {
            let postings = self.index.postings(term);
            let own_df = own_terms.iter().filter(|doc| doc.contains(term)).count();
            let idf = Self::idf(documents, (postings.len() + own_df) as f32);
            for posting in postings {
                let entry = &self.index.entries[posting.entry_id as usize];
                let score = Self::bm25(
                    idf,
                    f32::from(posting.term_freq),
                    f32::from(entry.token_count),
                    average,
                );
                *entry_scores.entry(posting.entry_id).or_default() += score;
            }
        }

        for (entry_id, score) in entry_scores {
            let entry = &self.index.entries[entry_id as usize];
            let command = &self.index.commands[entry.command_id as usize];
            if only.is_some_and(|name| name != command.name) {
                continue;
            }
            let (boost, kind) = match entry.kind {
                EntryKind::Example => (BOOST_EXAMPLE, Some(HitKind::Example)),
                EntryKind::Option => (BOOST_OPTION, Some(HitKind::Option)),
                EntryKind::Summary => (BOOST_SUMMARY, None),
            };
            let group = groups.entry(command.name.clone()).or_default();
            group.documented = command.source == Source::Man;
            group.summary.clone_from(&command.summary);
            group.synopsis = command.synopsis.first().cloned();
            group.scores.push(score * boost);
            if let Some(kind) = kind {
                group.hits.push(Hit {
                    kind,
                    text: entry.text.clone(),
                    description: entry.description.clone(),
                    dangerous: entry.dangerous,
                    score: score * boost,
                });
            }
        }

        for (example, doc) in self.examples.iter().zip(&own_terms) {
            if only.is_some_and(|name| name != example.command) {
                continue;
            }
            let mut score = 0.0;
            for term in &terms {
                let freq = doc.iter().filter(|word| *word == term).count();
                if freq == 0 {
                    continue;
                }
                let own_df = own_terms
                    .iter()
                    .filter(|other| other.contains(term))
                    .count();
                let idf = Self::idf(documents, (self.index.postings(term).len() + own_df) as f32);
                score += Self::bm25(idf, freq as f32, doc.len() as f32, average);
            }
            if score <= 0.0 {
                continue;
            }
            let group = groups.entry(example.command.clone()).or_default();
            group.documented = true;
            if let Some(command) = self.index.command(&example.command) {
                group.summary.clone_from(&command.summary);
                group.synopsis = command.synopsis.first().cloned();
            }
            group.scores.push(score * BOOST_OWN);
            group.hits.push(Hit {
                kind: HitKind::Own,
                text: example.line.clone(),
                description: example.description.clone(),
                dangerous: Danger::check(&example.line),
                score: score * BOOST_OWN,
            });
        }

        let named: HashSet<&String> = words.iter().collect();
        let mut commands: Vec<CommandResult> = groups
            .into_iter()
            .map(|(name, mut group)| {
                group.named = named.contains(&Tokenizer::stem(&name.to_lowercase()));
                (name, group)
            })
            .filter(|(_, group)| group.documented || group.named)
            .map(|(name, mut group)| {
                group.scores.sort_by(|a, b| b.total_cmp(a));
                let best = group.scores.first().copied().unwrap_or(0.0);
                let others: f32 = group.scores.iter().skip(1).take(OTHERS_COUNTED).sum();
                let score =
                    best + OTHERS_WEIGHT * others + if group.named { NAME_BONUS } else { 0.0 };
                group.hits.sort_by(|a, b| b.score.total_cmp(&a.score));
                group.hits.truncate(HITS_PER_COMMAND);
                let has_example = group.hits.iter().any(|hit| hit.kind != HitKind::Option);
                CommandResult {
                    name,
                    documented: group.documented,
                    summary: group.summary,
                    synopsis: if has_example { None } else { group.synopsis },
                    hits: group.hits,
                    score,
                }
            })
            .collect();
        commands.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.name.cmp(&b.name))
        });
        commands.truncate(limit);
        SearchResult { commands, terms }
    }

    /// Tokenizes the query, drops stopwords unless the word is the name of an indexed command,
    /// adds the synonym expansions of every remaining term and removes duplicates in order.
    /// Returns all terms and, separately, the stems of the query words themselves.
    fn terms(&self, query: &str) -> (Vec<String>, Vec<String>) {
        let mut terms: Vec<String> = Vec::new();
        let mut words: Vec<String> = Vec::new();
        for word in query
            .to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|word| !word.is_empty())
        {
            let stem = Tokenizer::stem(word);
            let is_command = self.index.command(word).is_some();
            if !is_command && (word.chars().count() < 2 || self.synonyms.is_stopword(&stem)) {
                continue;
            }
            for term in std::iter::once(&stem).chain(self.synonyms.expand(&stem)) {
                if !terms.contains(term) {
                    terms.push(term.clone());
                }
            }
            words.push(stem);
        }
        (terms, words)
    }

    /// Inverse document frequency `ln(1 + (n - df + 0.5) / (df + 0.5))`.
    fn idf(documents: f32, df: f32) -> f32 {
        (1.0 + (documents - df + 0.5) / (df + 0.5)).ln()
    }

    /// BM25 term score with `K1` and `B`.
    fn bm25(idf: f32, freq: f32, length: f32, average: f32) -> f32 {
        idf * freq * (K1 + 1.0) / (freq + K1 * (1.0 - B + B * length / average))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::command::Command;
    use crate::core::entry::Entry;
    use std::path::PathBuf;

    fn command(name: &str, summary: &str, synopsis: &str) -> Command {
        Command {
            name: name.into(),
            path: PathBuf::from(format!("/usr/bin/{name}")),
            mtime: 1,
            source: Source::Man,
            summary: summary.into(),
            synopsis: vec![synopsis.into()],
        }
    }

    fn index() -> Index {
        let commands = vec![
            command(
                "find",
                "search for files in a directory hierarchy",
                "find [-H] [-L] [-P] [starting-point...] [expression]",
            ),
            command(
                "man",
                "an interface to the system reference manuals",
                "man [man options] [[section] page ...] ...",
            ),
            command(
                "rm",
                "remove files or directories",
                "rm [OPTION]... [FILE]...",
            ),
            command(
                "unzip",
                "list, test and extract compressed files in a ZIP archive",
                "unzip [-Z] file[.zip] [-d exdir]",
            ),
        ];
        let summary =
            |id: u32, c: &Command| Entry::new(id, EntryKind::Summary, &c.name, &c.summary, false);
        let mut entries: Vec<Entry> = commands
            .iter()
            .enumerate()
            .map(|(id, c)| summary(id as u32, c))
            .collect();
        entries.extend([
            Entry::new(0, EntryKind::Option, "-mtime n", "File's data was last modified less than, more than or exactly n*24 hours ago.", false),
            Entry::new(0, EntryKind::Option, "-delete", "Delete files; true if removal succeeded.", true),
            Entry::new(0, EntryKind::Example, "find $HOME -mtime 0", "Search for files in your home directory which have been modified in the last twenty-four hours.", false),
            Entry::new(2, EntryKind::Option, "-r, -R, --recursive", "remove directories and their contents recursively", false),
            Entry::new(3, EntryKind::Option, "-d exdir", "An optional directory to which to extract files.", false),
            Entry::new(3, EntryKind::Example, "unzip -j letters", "To extract all members of letters.zip into the current directory only", false),
        ]);
        Index::new(1, "en", commands, entries)
    }

    fn names(result: &SearchResult) -> Vec<&str> {
        result
            .commands
            .iter()
            .map(|command| command.name.as_str())
            .collect()
    }

    #[test]
    fn german_query_finds_unzip() {
        let (index, synonyms) = (index(), Synonyms::shipped());
        let result = Search::new(&index, &synonyms, &[]).run("zip ordner extrahieren", 5, None);
        assert_eq!(names(&result)[0], "unzip");
        let unzip = &result.commands[0];
        assert_eq!(unzip.hits[0].kind, HitKind::Example);
        assert!(unzip.synopsis.is_none());
    }

    #[test]
    fn old_files_query_finds_find_with_options_and_synopsis() {
        let (index, synonyms) = (index(), Synonyms::shipped());
        let result =
            Search::new(&index, &synonyms, &[]).run("dateien älter als 30 tage löschen", 5, None);
        assert_eq!(names(&result)[0], "find");
        let find = &result.commands[0];
        let texts: Vec<&str> = find.hits.iter().map(|hit| hit.text.as_str()).collect();
        assert!(texts.contains(&"-mtime n") && texts.contains(&"-delete"));
        assert!(find.hits.iter().any(|hit| hit.dangerous));
        assert!(!result.terms.contains(&"als".to_string()));
    }

    #[test]
    fn synonyms_do_not_give_the_name_bonus() {
        let (index, synonyms) = (index(), Synonyms::shipped());
        let mut commands = index.commands.clone();
        commands.push(Command {
            name: "dir".into(),
            source: Source::NameOnly,
            summary: String::new(),
            synopsis: Vec::new(),
            ..commands[0].clone()
        });
        let mut entries = index.entries.clone();
        entries.push(Entry::new(4, EntryKind::Summary, "dir", "", false));
        let index = Index::new(1, "en", commands, entries);
        let result = Search::new(&index, &synonyms, &[]).run("ordner extrahieren", 5, None);
        assert_eq!(names(&result)[0], "unzip");
        assert!(!names(&result).contains(&"dir"));
        let dir = Search::new(&index, &synonyms, &[]).run("dir", 5, None);
        assert_eq!(names(&dir)[0], "dir");
        assert!(!dir.commands[0].documented);
    }

    #[test]
    fn english_query_finds_the_same() {
        let (index, synonyms) = (index(), Synonyms::shipped());
        let search = Search::new(&index, &synonyms, &[]);
        assert_eq!(
            names(&search.run("delete files older than 30 days", 5, None))[0],
            "find"
        );
        assert_eq!(
            names(&search.run("unpack a folder from a zip", 5, None))[0],
            "unzip"
        );
    }

    #[test]
    fn stopword_that_is_a_command_stays() {
        let (index, synonyms) = (index(), Synonyms::shipped());
        let result = Search::new(&index, &synonyms, &[]).run("wie kann ich man benutzen", 5, None);
        assert_eq!(names(&result)[0], "man");
    }

    #[test]
    fn own_examples_rank_first_and_command_filter_applies() {
        let (index, synonyms) = (index(), Synonyms::shipped());
        let own = [Example {
            id: 1,
            command: "unzip".into(),
            line: "unzip <archive> \"<folder>/*\"".into(),
            description: "Ordner aus einem ZIP-Archiv entpacken".into(),
            tags: vec!["zip".into(), "ordner".into()],
        }];
        let search = Search::new(&index, &synonyms, &own);
        let result = search.run("zip ordner entpacken", 5, None);
        assert_eq!(result.commands[0].hits[0].kind, HitKind::Own);
        let only = search.run("dateien löschen", 5, Some("rm"));
        assert_eq!(names(&only), ["rm"]);
    }

    #[test]
    fn unknown_words_give_no_results_but_report_terms() {
        let (index, synonyms) = (index(), Synonyms::shipped());
        let result = Search::new(&index, &synonyms, &[]).run("xyzzy plugh", 5, None);
        assert!(result.commands.is_empty());
        assert_eq!(result.terms, ["xyzzy", "plugh"]);
    }
}
