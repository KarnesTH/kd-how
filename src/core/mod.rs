pub mod examples;
pub mod manual;
pub mod parser;
pub mod storage;
pub mod vectors;

use std::collections::{HashMap, HashSet};

use serde::Deserialize;

use examples::Example;
use manual::{Entry, Kind, Manual, Page};
use parser::{Parser, Question, similar, split_compound};
use storage::Learned;
use vectors::{Vector, VectorStore};

const WORDS: &[&str] = &[
    include_str!("../../data/words.de.json"),
    include_str!("../../data/words.en.json"),
];
const PAGE_WEIGHT: f32 = 0.5;
const SYNOPSIS_SHARE: f32 = 1.0;
const CONCEPT_WEIGHT: f32 = 0.2;
const CONCEPT_SHARE: f32 = 0.5;
const NAME_BONUS: f32 = 0.3;
const MIN_SCORE: f32 = 0.1;
const SURE_PICKS: usize = 2;
const RELATIVE_FLOOR: f32 = 0.6;
const PER_COMMAND: usize = 2;
const LEARNED_BOOST: f32 = 1.0;
const SAME_QUESTION: f32 = 0.75;

#[derive(Clone, Debug, PartialEq)]
pub struct Answer {
    pub command: String,
    pub section: String,
    pub summary: String,
    pub line: String,
    pub title: String,
    pub text: String,
    pub command_line: String,
    pub placeholders: Vec<String>,
    pub english: bool,
    pub own: bool,
    pub danger: bool,
}

#[derive(Debug, PartialEq)]
pub enum Outcome {
    Sure(Answer),
    Choices(Vec<Answer>),
    Unknown,
}

#[derive(Deserialize)]
struct Words {
    stopwords: Vec<String>,
    #[serde(default)]
    translations: HashMap<String, Vec<String>>,
    danger: DangerWords,
}

#[derive(Deserialize)]
struct DangerWords {
    actions: Vec<String>,
    objects: Vec<String>,
    safe: Vec<String>,
}

/// Stems that mark an entry as dangerous: an action on an object, unless a safe phrase (like
/// "standard output") appears.
struct Danger {
    actions: HashSet<String>,
    objects: HashSet<String>,
    safe: Vec<Vec<String>>,
}

#[derive(Default)]
struct Votes {
    picks: usize,
    rejects: usize,
}

/// What a document of the vector store describes: a whole page (name, summary, synopsis and
/// the first paragraph of the description) or one entry of it.
#[derive(Clone, Copy)]
enum Document {
    Page,
    Entry(usize, usize),
}

pub struct Finder {
    parser: Parser,
    store: VectorStore,
    vocabulary: HashSet<String>,
    danger: Danger,
    pages: Vec<Page>,
    documents: Vec<Document>,
    token_sets: Vec<HashSet<String>>,
    page_documents: Vec<usize>,
    history: Vec<Learned>,
}

impl Finder {
    /// Adds every own example as a page of its own (marked as own) with one example entry whose
    /// context are its tags. Puts one page document (name, the summary twice, synopsis line)
    /// and one document per
    /// entry (command name, line and text) and per paragraph of its context of every page into
    /// the vector store, plus every picked entry of the history with its question
    /// tokens. Stopwords of all languages apply to the texts; compounds (see
    /// `parser::split_compound`) also get their parts, with the words of all documents as
    /// vocabulary.
    pub fn new(
        mut manual: Manual,
        history: Vec<Learned>,
        examples: &[Example],
    ) -> Result<Self, String> {
        manual.pages.extend(examples.iter().map(|example| Page {
            name: example.command.clone(),
            section: String::new(),
            summary: example.description.clone(),
            english: false,
            own: true,
            entries: vec![Entry {
                kind: Kind::Example,
                line: example.line.clone(),
                text: example.description.clone(),
                context: example.tags.join(" "),
            }],
        }));
        let mut stopwords = Vec::new();
        let mut translations = Vec::new();
        let mut danger_words = Vec::new();
        for text in WORDS {
            let words: Words = serde_json::from_str(text).map_err(|error| error.to_string())?;
            stopwords.extend(words.stopwords);
            translations.extend(words.translations);
            danger_words.push(words.danger);
        }
        let parser = Parser::new(&stopwords, &translations);
        let mut danger = Danger {
            actions: HashSet::new(),
            objects: HashSet::new(),
            safe: Vec::new(),
        };
        for words in danger_words {
            danger
                .actions
                .extend(words.actions.iter().flat_map(|word| parser.text(word)));
            danger
                .objects
                .extend(words.objects.iter().flat_map(|word| parser.text(word)));
            danger
                .safe
                .extend(words.safe.iter().map(|phrase| parser.text(phrase)));
        }

        let mut documents = Vec::new();
        let mut texts = Vec::new();
        let mut page_documents = Vec::new();
        for (page_index, page) in manual.pages.iter().enumerate() {
            let synopsis = page
                .entries
                .iter()
                .find(|entry| entry.kind == Kind::Synopsis)
                .map(|entry| entry.line.clone())
                .unwrap_or_default();
            page_documents.push(documents.len());
            documents.push(Document::Page);
            texts.push(parser.text(&format!(
                "{} {} {} {synopsis}",
                page.name, page.summary, page.summary
            )));
            for (entry_index, entry) in page.entries.iter().enumerate() {
                documents.push(Document::Entry(page_index, entry_index));
                texts.push(parser.text(&format!("{} {} {}", page.name, entry.line, entry.text)));
                for paragraph in entry.context.lines() {
                    documents.push(Document::Entry(page_index, entry_index));
                    texts.push(parser.text(&format!("{} {paragraph}", page.name)));
                }
            }
        }
        let vocabulary: HashSet<String> = texts
            .iter()
            .flatten()
            .filter(|token| token.chars().count() >= 3)
            .cloned()
            .collect();
        let mut compounds: HashMap<String, Vec<String>> = HashMap::new();
        for tokens in &mut texts {
            let mut parts = Vec::new();
            for token in tokens.iter() {
                let split = compounds
                    .entry(token.clone())
                    .or_insert_with(|| split_compound(token, &vocabulary));
                parts.extend(split.iter().cloned());
            }
            tokens.extend(parts);
        }
        for learned in history.iter().filter(|learned| learned.picked) {
            if let Some((page, entry)) = Self::find(&manual.pages, &learned.command, &learned.line)
            {
                documents.push(Document::Entry(page, entry));
                texts.push(learned.tokens.clone());
            }
        }
        Ok(Finder {
            parser,
            token_sets: texts
                .iter()
                .map(|tokens| tokens.iter().cloned().collect())
                .collect(),
            store: VectorStore::new(&texts),
            vocabulary,
            danger,
            pages: manual.pages,
            documents,
            page_documents,
            history,
        })
    }

    /// Answers a question; its compounds get their parts like the documents. Returns `Unknown`
    /// when no word of it appears in the manual.
    ///
    /// Earlier choices for the same question (see `same_question`) count first: an entry picked
    /// at least twice and more often than rejected is `Sure`.
    ///
    /// Otherwise the similarity of the question with a document is half its concept similarity
    /// (a word with its translations as alternatives, see `VectorStore::concept_similarity`)
    /// and half the higher cosine similarity of the words alone and with translations. An entry
    /// scores half the similarity of its page plus half its own (the synopsis takes the page's),
    /// plus 0.2 times the share of the question's concepts found in the entry, plus the name
    /// bonus of its command (see `name_bonus`). Kept are entries from 0.1 and at least 0.6
    /// times the best score (rejected ones included); entries picked before get a boost,
    /// entries rejected more often than picked and the `rejected` ones are left out. `Choices`
    /// holds the best `limit` entries with different command lines, at most two per command.
    /// With `only` just the entries of that command count. The English question tokens are
    /// returned for the history.
    pub fn ask(
        &self,
        input: &str,
        limit: usize,
        rejected: &[(String, String)],
        only: Option<&str>,
    ) -> (Outcome, Vec<String>) {
        let mut question = self.parser.question(input);
        for concept in &mut question.concepts {
            let parts = split_compound(&concept[0], &self.vocabulary);
            for part in parts {
                if !question.native.contains(&part) {
                    question.native.push(part.clone());
                }
                if !question.english.contains(&part) {
                    question.english.push(part.clone());
                }
                concept.push(part);
            }
        }
        let tokens = question.english.clone();
        if !tokens.iter().any(|token| self.store.knows(token)) {
            return (Outcome::Unknown, tokens);
        }

        let mut votes: HashMap<(usize, usize), Votes> = HashMap::new();
        for learned in &self.history {
            if !Self::same_question(&learned.tokens, &tokens) {
                continue;
            }
            if let Some(key) = Self::find(&self.pages, &learned.command, &learned.line) {
                let vote = votes.entry(key).or_default();
                if learned.picked {
                    vote.picks += 1;
                } else {
                    vote.rejects += 1;
                }
            }
        }
        let rejected_now = |key: &(usize, usize)| {
            let page = &self.pages[key.0];
            let line = &page.entries[key.1].line;
            rejected
                .iter()
                .any(|(command, other)| *command == page.name && other == line)
        };
        let sure = votes
            .iter()
            .filter(|(key, vote)| {
                vote.picks >= SURE_PICKS
                    && vote.picks > vote.rejects
                    && !rejected_now(key)
                    && only.is_none_or(|name| self.pages[key.0].name == name)
            })
            .max_by_key(|(_, vote)| vote.picks);
        if let Some((key, _)) = sure {
            return (Outcome::Sure(self.answer(*key, &question)), tokens);
        }

        let native: Vector = self.store.vector(&question.native);
        let english: Vector = self.store.vector(&question.english);
        let similarity = |document: usize| {
            let cosine = self
                .store
                .similarity(&native, document)
                .max(self.store.similarity(&english, document));
            CONCEPT_SHARE * self.store.concept_similarity(&question.concepts, document)
                + (1.0 - CONCEPT_SHARE) * cosine
        };
        let page_scores: Vec<f32> = self
            .page_documents
            .iter()
            .map(|document| similarity(*document))
            .collect();
        let bonuses: Vec<f32> = (0..self.pages.len())
            .map(|page| self.name_bonus(page, &question.native))
            .collect();
        let covers = |document: usize, concept: &[String]| {
            concept
                .iter()
                .any(|word| self.token_sets[document].contains(word))
        };
        let concepts = question.concepts.len().max(1) as f32;
        let mut best: HashMap<(usize, usize), f32> = HashMap::new();
        for (index, document) in self.documents.iter().enumerate() {
            let Document::Entry(page, entry) = *document else {
                continue;
            };
            if only.is_some_and(|name| self.pages[page].name != name) {
                continue;
            }
            let found = question
                .concepts
                .iter()
                .filter(|concept| covers(index, concept))
                .count() as f32;
            let own = if self.pages[page].entries[entry].kind == Kind::Synopsis {
                SYNOPSIS_SHARE * page_scores[page]
            } else {
                similarity(index)
            };
            let score = PAGE_WEIGHT * page_scores[page]
                + (1.0 - PAGE_WEIGHT) * own
                + CONCEPT_WEIGHT * found / concepts
                + bonuses[page];
            let slot = best.entry((page, entry)).or_insert(0.0);
            *slot = slot.max(score);
        }

        let top = best.values().copied().fold(0.0, f32::max);
        let floor = MIN_SCORE.max(RELATIVE_FLOOR * top);
        let mut ranking: Vec<((usize, usize), f32)> = best
            .into_iter()
            .filter(|(key, _)| !rejected_now(key))
            .filter(|(_, score)| *score >= floor)
            .filter_map(|(key, score)| match votes.get(&key) {
                Some(vote) if vote.rejects > vote.picks => None,
                Some(vote) if vote.picks > 0 => Some((key, score + LEARNED_BOOST)),
                _ => Some((key, score)),
            })
            .collect();
        ranking.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));

        let mut per_command: HashMap<usize, usize> = HashMap::new();
        let mut lines = HashSet::new();
        let mut answers = Vec::new();
        for (key, _) in ranking {
            if answers.len() >= limit.max(1) {
                break;
            }
            let count = per_command.entry(key.0).or_insert(0);
            if *count >= PER_COMMAND {
                continue;
            }
            let answer = self.answer(key, &question);
            if lines.insert(answer.command_line.clone()) {
                *count += 1;
                answers.push(answer);
            }
        }
        let outcome = if answers.is_empty() {
            Outcome::Unknown
        } else {
            Outcome::Choices(answers)
        };
        (outcome, tokens)
    }

    /// Checks whether a manual page or an own example exists for the command.
    pub fn knows(&self, command: &str) -> bool {
        self.pages.iter().any(|page| page.name == command)
    }

    /// Bonus for a page whose command the question names: 0.3 when a word is the command,
    /// 0.15 when the command starts or ends with a word of at least three characters (`zip` in
    /// `unzip`).
    fn name_bonus(&self, page: usize, words: &[String]) -> f32 {
        let name = self.pages[page].name.to_lowercase();
        if words.contains(&name) {
            NAME_BONUS
        } else if words.iter().any(|word| {
            word.chars().count() >= 3
                && (name.starts_with(word.as_str()) || name.ends_with(word.as_str()))
        }) {
            NAME_BONUS / 2.0
        } else {
            0.0
        }
    }

    /// Finds page and entry index of a command's entry line among all pages of the command.
    fn find(pages: &[Page], command: &str, line: &str) -> Option<(usize, usize)> {
        pages
            .iter()
            .enumerate()
            .filter(|(_, page)| page.name == command)
            .find_map(|(index, page)| {
                let entry = page.entries.iter().position(|entry| entry.line == line)?;
                Some((index, entry))
            })
    }

    /// Builds the answer of an entry: the command line (see `Page::command`) with the values of
    /// the question and the placeholders left, the entry text without a trailing incomplete
    /// sentence (one ending in `:`) and as title its first sentence, for the synopsis the
    /// summary of the page. It is dangerous when summary, description, line and text name an
    /// action and an object of the danger words and no safe phrase.
    fn answer(&self, (page, entry): (usize, usize), question: &Question) -> Answer {
        let page = &self.pages[page];
        let entry = &page.entries[entry];
        let mut text = entry.text.trim().to_string();
        if text.ends_with(':')
            && let Some(end) = text.rfind(". ")
        {
            text.truncate(end + 1);
        }
        let title = match entry.kind {
            Kind::Synopsis => page.summary.clone(),
            Kind::Option | Kind::Example if text.is_empty() => page.summary.clone(),
            Kind::Option | Kind::Example => text
                .split_once(". ")
                .map_or(text.as_str(), |(first, _)| first)
                .trim_end_matches(['.', ':'])
                .to_string(),
        };
        let command = page.command(entry, &question.paths, &question.texts);
        let description = page
            .entries
            .iter()
            .find(|entry| entry.kind == Kind::Synopsis)
            .map_or("", |entry| entry.text.as_str());
        let checked: HashSet<String> = self
            .parser
            .text(&format!(
                "{} {description} {} {}",
                page.summary, entry.line, entry.text
            ))
            .into_iter()
            .collect();
        let danger = checked
            .iter()
            .any(|word| self.danger.actions.contains(word))
            && checked
                .iter()
                .any(|word| self.danger.objects.contains(word))
            && !self
                .danger
                .safe
                .iter()
                .any(|phrase| phrase.iter().all(|word| checked.contains(word)));
        Answer {
            command: page.name.clone(),
            section: page.section.clone(),
            summary: page.summary.clone(),
            line: entry.line.clone(),
            title,
            text,
            command_line: command.line,
            placeholders: command.placeholders,
            english: page.english,
            own: page.own,
            danger,
        }
    }

    /// Two questions are the same when at least 75 % of the tokens of each have a match in the
    /// other, exactly or as a typo (see `parser::similar`).
    fn same_question(a: &[String], b: &[String]) -> bool {
        let share = |from: &[String], to: &[String]| {
            if from.is_empty() {
                return 0.0;
            }
            let matched = from
                .iter()
                .filter(|token| to.iter().any(|other| similar(token, other)))
                .count();
            matched as f32 / from.len() as f32
        };
        share(a, b) >= SAME_QUESTION && share(b, a) >= SAME_QUESTION
    }
}

/// FNV-1a hash of the bytes.
pub fn fnv(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(kind: Kind, line: &str, text: &str) -> Entry {
        Entry {
            kind,
            line: line.into(),
            text: text.into(),
            context: String::new(),
        }
    }

    fn manual() -> Manual {
        let page = |name: &str, summary: &str, english: bool, entries: Vec<Entry>| Page {
            name: name.into(),
            section: "1".into(),
            summary: summary.into(),
            english,
            own: false,
            entries,
        };
        Manual {
            fingerprint: 0,
            pages: vec![
                page(
                    "sort",
                    "Zeilen von Textdateien sortieren",
                    false,
                    vec![
                        entry(
                            Kind::Synopsis,
                            "sort [OPTION]… [DATEI]…",
                            "Sortierte Verkettung aller DATEI(en) ausgeben.",
                        ),
                        entry(Kind::Option, "-r, --reverse", "Ergebnis umkehren"),
                    ],
                ),
                page(
                    "find",
                    "in einer Verzeichnishierarchie nach Dateien suchen",
                    false,
                    vec![
                        entry(Kind::Synopsis, "find [Startpunkt …] [Ausdruck]", ""),
                        entry(
                            Kind::Option,
                            "-mtime n",
                            "Die Daten der Datei wurden zuletzt vor n*24 Stunden geändert.",
                        ),
                        entry(Kind::Option, "-delete", "Dateien löschen."),
                    ],
                ),
                page(
                    "zip",
                    "package and compress (archive) files",
                    true,
                    vec![
                        entry(Kind::Synopsis, "zip [-r] zipfile [file …]", ""),
                        entry(
                            Kind::Option,
                            "-x files, --exclude files",
                            "Explicitly exclude the specified files.",
                        ),
                    ],
                ),
            ],
        }
    }

    fn learned(picked: bool, command: &str, line: &str, tokens: &[String]) -> Learned {
        Learned {
            picked,
            command: command.into(),
            line: line.into(),
            tokens: tokens.to_vec(),
        }
    }

    fn lines(outcome: &Outcome) -> Vec<String> {
        match outcome {
            Outcome::Sure(answer) => vec![format!("{} {}", answer.command, answer.line)],
            Outcome::Choices(answers) => answers
                .iter()
                .map(|answer| format!("{} {}", answer.command, answer.line))
                .collect(),
            Outcome::Unknown => Vec::new(),
        }
    }

    #[test]
    fn offers_the_fitting_command_first() {
        let finder = Finder::new(manual(), Vec::new(), &[]).unwrap();
        let (outcome, _) = finder.ask("Dateien sortieren", 3, &[], None);
        assert!(matches!(outcome, Outcome::Choices(_)));
        assert!(lines(&outcome)[0].starts_with("sort "));
    }

    #[test]
    fn translates_into_english_pages_and_names_the_command() {
        let finder = Finder::new(manual(), Vec::new(), &[]).unwrap();
        let (outcome, _) = finder.ask("zip erstellen und ordner ausschliessen", 3, &[], None);
        assert_eq!(lines(&outcome)[0], "zip -x files, --exclude files");
    }

    #[test]
    fn warns_about_entries_that_delete_files() {
        let finder = Finder::new(manual(), Vec::new(), &[]).unwrap();
        let question = finder.parser.question("");
        let find = finder
            .pages
            .iter()
            .position(|page| page.name == "find")
            .unwrap();
        let sort = finder
            .pages
            .iter()
            .position(|page| page.name == "sort")
            .unwrap();
        assert!(finder.answer((find, 2), &question).danger);
        assert!(!finder.answer((find, 1), &question).danger);
        assert!(!finder.answer((sort, 1), &question).danger);
    }

    #[test]
    fn finds_own_examples_and_searches_only_one_command() {
        let example = Example {
            id: 1,
            command: "tar".into(),
            line: "tar -czf backup.tar.gz --exclude=node_modules projekt".into(),
            description: "Projekt ohne node_modules sichern".into(),
            tags: vec!["sicherung".into()],
        };
        let finder = Finder::new(manual(), Vec::new(), &[example]).unwrap();
        let (outcome, _) = finder.ask("projekt sichern ohne node_modules", 3, &[], None);
        let Outcome::Choices(answers) = outcome else {
            panic!("no choices");
        };
        assert!(answers[0].own);
        assert_eq!(
            answers[0].command_line,
            "tar -czf backup.tar.gz --exclude=node_modules projekt"
        );

        let (outcome, _) = finder.ask("Dateien löschen", 3, &[], Some("sort"));
        assert!(lines(&outcome).iter().all(|line| line.starts_with("sort ")));
        assert!(finder.knows("tar") && !finder.knows("gibtsnicht"));
    }

    #[test]
    fn admits_when_no_word_is_known() {
        let finder = Finder::new(manual(), Vec::new(), &[]).unwrap();
        let (outcome, _) = finder.ask("wie wird das wetter", 3, &[], None);
        assert_eq!(outcome, Outcome::Unknown);
    }

    #[test]
    fn leaves_out_rejected_entries_and_offers_the_next() {
        let finder = Finder::new(manual(), Vec::new(), &[]).unwrap();
        let (first, _) = finder.ask("Dateien sortieren", 1, &[], None);
        let rejected = vec![("sort".to_string(), "sort [OPTION]… [DATEI]…".to_string())];
        let (second, _) = finder.ask("Dateien sortieren", 1, &rejected, None);
        assert_eq!(lines(&first), ["sort sort [OPTION]… [DATEI]…"]);
        assert_ne!(lines(&second), lines(&first));
    }

    #[test]
    fn learns_from_picks_and_becomes_sure_after_two() {
        let question = "alte Dateien löschen";
        let tokens = Finder::new(manual(), Vec::new(), &[])
            .unwrap()
            .ask(question, 3, &[], None)
            .1;
        let once = vec![learned(true, "find", "-mtime n", &tokens)];
        let finder = Finder::new(manual(), once.clone(), &[]).unwrap();
        let (outcome, _) = finder.ask(question, 3, &[], None);
        assert!(matches!(outcome, Outcome::Choices(_)));
        assert_eq!(lines(&outcome)[0], "find -mtime n");

        let mut twice = once;
        twice.push(learned(true, "find", "-mtime n", &tokens));
        let finder = Finder::new(manual(), twice, &[]).unwrap();
        let (outcome, _) = finder.ask("alte Dateien loschen", 3, &[], None);
        assert!(matches!(outcome, Outcome::Sure(_)));
        assert_eq!(lines(&outcome), ["find -mtime n"]);
    }

    #[test]
    fn leaves_out_entries_rejected_more_often_than_picked() {
        let question = "Dateien sortieren";
        let tokens = Finder::new(manual(), Vec::new(), &[])
            .unwrap()
            .ask(question, 3, &[], None)
            .1;
        let history = vec![learned(false, "sort", "sort [OPTION]… [DATEI]…", &tokens)];
        let finder = Finder::new(manual(), history, &[]).unwrap();
        let (outcome, _) = finder.ask(question, 3, &[], None);
        assert!(!lines(&outcome).contains(&"sort sort [OPTION]… [DATEI]…".to_string()));
    }

    #[test]
    fn same_question_tolerates_typos_but_not_other_words() {
        let tokens =
            |text: &str| -> Vec<String> { text.split_whitespace().map(str::to_string).collect() };
        assert!(Finder::same_question(
            &tokens("alt datei losch"),
            &tokens("alt datei losche")
        ));
        assert!(Finder::same_question(
            &tokens("alt datei losch"),
            &tokens("alt datie losch")
        ));
        assert!(!Finder::same_question(
            &tokens("alt datei losch"),
            &tokens("datei sorti")
        ));
    }
}
