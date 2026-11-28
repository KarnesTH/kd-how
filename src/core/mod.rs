pub mod classifier;
pub mod parser;
pub mod storage;
pub mod tasks;

use classifier::Classifier;
use parser::{Parser, Query};
use tasks::{Answer, Tasks};

const SURE_SCORE: f32 = 0.4;
const SURE_MARGIN: f32 = 0.08;
const SURE_COVERAGE: f32 = 0.75;
const MIN_SCORE: f32 = 0.2;
const MISSING_FORMAT: f32 = 0.5;

#[derive(Debug, PartialEq)]
pub enum Outcome {
    Sure(Answer),
    Unsure(Vec<Answer>),
    Unknown,
}

pub struct Finder {
    parser: Parser,
    classifier: Classifier,
    tasks: Tasks,
    learned: Vec<(usize, Vec<String>)>,
}

impl Finder {
    /// Trains the classifier on every phrase of both languages, parsed like a user input, plus
    /// every choice from the history as an additional document of its task.
    pub fn new(tasks: Tasks, history: &[(String, Vec<String>)]) -> Self {
        let parser = Parser::new(&tasks.stopwords());
        let mut documents: Vec<(usize, Vec<String>)> = tasks
            .phrases()
            .into_iter()
            .map(|(index, phrase)| {
                let mut tokens = parser.parse(phrase).tokens();
                tokens.extend(tasks.list[index].features.iter().cloned());
                (index, tokens)
            })
            .collect();
        let learned: Vec<(usize, Vec<String>)> = history
            .iter()
            .filter_map(|(id, tokens)| Some((tasks.index(id)?, tokens.clone())))
            .collect();
        documents.extend(learned.iter().cloned());
        let classifier = Classifier::train(tasks.list.len(), &documents);
        Finder {
            parser,
            classifier,
            tasks,
            learned,
        }
    }

    /// Parses the input and ranks the tasks from 0.2 on; tasks whose archive format is not
    /// named in the query then get half their score. Returns `Sure` when the query has at least
    /// one word and at least two tokens (words and features), at least 75 % of its words are
    /// known, the best task has its format, reaches 0.4 and leads the second by 0.08. Otherwise
    /// `Unsure` with up to `limit` of these tasks, or `Unknown` when there are none. The query is
    /// returned for the history.
    pub fn ask(&self, input: &str, german: bool, limit: usize) -> (Outcome, Query) {
        let query = self.parser.parse(input);
        let mut ranking = self.classifier.rank(&query.tokens());
        ranking.retain(|entry| entry.score >= MIN_SCORE);
        for entry in &mut ranking {
            if !self.has_format(entry.task, &query) {
                entry.score *= MISSING_FORMAT;
            }
        }
        ranking.sort_by(|a, b| b.score.total_cmp(&a.score));
        let understood = !query.stems.is_empty()
            && query.tokens().len() >= 2
            && self.classifier.coverage(&query.stems) >= SURE_COVERAGE;
        let outcome = match ranking.as_slice() {
            [] => Outcome::Unknown,
            [best, rest @ ..]
            if understood
                && self.has_format(best.task, &query)
                && best.score >= SURE_SCORE
                && rest
                .first()
                .is_none_or(|second| best.score - second.score >= SURE_MARGIN) =>
                {
                    Outcome::Sure(self.tasks.answer(best.task, &query.slots, german))
                }
            _ => {
                let answers: Vec<Answer> = ranking
                    .iter()
                    .take(limit.max(1))
                    .map(|ranking| self.tasks.answer(ranking.task, &query.slots, german))
                    .collect();
                if answers.is_empty() {
                    Outcome::Unknown
                } else {
                    Outcome::Unsure(answers)
                }
            }
        };
        (outcome, query)
    }

    /// Checks that every archive format the task needs (`fmt:` features) is named in the query,
    /// or that the user already chose this task for exactly these tokens.
    fn has_format(&self, task: usize, query: &Query) -> bool {
        let tokens = query.tokens();
        if self
            .learned
            .iter()
            .any(|(learned, learned_tokens)| *learned == task && *learned_tokens == tokens)
        {
            return true;
        }
        self.tasks.list[task]
            .features
            .iter()
            .filter(|feature| feature.starts_with("fmt:"))
            .all(|feature| query.features.contains(feature))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finder() -> Finder {
        Finder::new(Tasks::load().unwrap(), &[])
    }

    fn task(outcome: &Outcome) -> Option<&str> {
        match outcome {
            Outcome::Sure(answer) => Some(answer.task.as_str()),
            _ => None,
        }
    }

    fn first(outcome: &Outcome) -> Option<&str> {
        match outcome {
            Outcome::Sure(answer) => Some(answer.task.as_str()),
            Outcome::Unsure(answers) => answers.first().map(|answer| answer.task.as_str()),
            Outcome::Unknown => None,
        }
    }

    #[test]
    fn understands_typical_requests() {
        let finder = finder();
        let cases = [
            (
                "Bestimmte Verzeichnisse aus einer .zip extrahieren",
                "zip.extract.select",
            ),
            ("zip datei entpacken", "zip.extract"),
            ("backup.zip nach /tmp/ziel entpacken", "zip.extract.to"),
            ("was ist in der zip drin", "zip.list"),
            ("ordner als zip packen", "zip.create"),
            ("tar.gz entpacken", "tar.extract"),
            ("dateien älter als 30 tage löschen", "find.older.delete"),
            ("alte dateien anzeigen", "find.older.list"),
            ("dateien größer als 500 mb finden", "find.large"),
            ("in welcher datei steht \"TODO\"", "grep.text"),
            ("wie viel platz ist noch frei", "disk.free"),
            ("welche ports sind offen", "ports.listen"),
            ("skript ausführbar machen", "chmod.exec"),
            ("extract specific folders from a zip", "zip.extract.select"),
            ("delete files older than 7 days", "find.older.delete"),
            ("show listening ports", "ports.listen"),
            (
                "verzeichnise aus zip extrahiren bestimmte",
                "zip.extract.select",
            ),
        ];
        let mut failures = Vec::new();
        for (input, expected) in cases {
            let (outcome, _) = finder.ask(input, true, 3);
            if task(&outcome) != Some(expected) {
                failures.push(format!("{input:?}: expected {expected}, got {outcome:?}"));
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn asks_back_on_typos_with_the_right_task_first() {
        let finder = finder();
        let (outcome, _) = finder.ask("zip entpakcen", true, 3);
        assert_eq!(first(&outcome), Some("zip.extract"));
    }

    #[test]
    fn asks_back_when_the_archive_format_is_not_named() {
        let finder = finder();
        let (outcome, _) = finder.ask("Verzeichnisse komprimieren", true, 3);
        assert!(!matches!(outcome, Outcome::Sure(_)));
        assert_eq!(first(&outcome), Some("zip.create"));
    }

    #[test]
    fn never_picks_an_archive_task_without_an_archive() {
        let finder = finder();
        let (outcome, _) = finder.ask("Bestimmte Texte in Dateien finden", true, 3);
        assert_eq!(first(&outcome), Some("grep.text"));
    }

    #[test]
    fn never_is_sure_about_half_understood_requests() {
        let finder = finder();
        for input in ["zip", "festplatte formatieren", "datei", "ordner"] {
            let (outcome, _) = finder.ask(input, true, 3);
            assert!(!matches!(outcome, Outcome::Sure(_)), "{input}: {outcome:?}");
        }
    }

    #[test]
    fn every_training_phrase_ranks_its_own_task_first() {
        let tasks = Tasks::load().unwrap();
        let phrases: Vec<(String, String)> = tasks
            .phrases()
            .into_iter()
            .map(|(index, phrase)| (tasks.list[index].id.clone(), phrase.to_string()))
            .collect();
        let finder = Finder::new(tasks, &[]);
        let failures: Vec<String> = phrases
            .iter()
            .filter_map(|(id, phrase)| {
                let (outcome, _) = finder.ask(phrase, true, 3);
                (first(&outcome) != Some(id.as_str()))
                    .then(|| format!("{phrase:?}: expected {id}, got {:?}", first(&outcome)))
            })
            .collect();
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn keeps_similar_tasks_apart() {
        let finder = finder();
        let (outcome, _) = finder.ask("inhalt der zip anzeigen", true, 3);
        assert_eq!(task(&outcome), Some("zip.list"));
        let (outcome, _) = finder.ask("alte dateien finden", true, 3);
        assert_ne!(task(&outcome), Some("find.older.delete"));
    }

    #[test]
    fn admits_when_it_does_not_understand() {
        let finder = finder();
        let (outcome, _) = finder.ask("wie wird das wetter morgen", true, 3);
        assert!(!matches!(outcome, Outcome::Sure(_)), "{outcome:?}");
        let (outcome, _) = finder.ask("xyzzy plugh", true, 3);
        assert_eq!(outcome, Outcome::Unknown);
    }

    #[test]
    fn learns_from_the_history() {
        let tasks = Tasks::load().unwrap();
        let parser = Parser::new(&tasks.stopwords());
        let tokens = parser.parse("archiv auspacken").tokens();
        let history: Vec<(String, Vec<String>)> = (0..3)
            .map(|_| ("tar.extract".to_string(), tokens.clone()))
            .collect();
        let finder = Finder::new(tasks, &history);
        let (outcome, _) = finder.ask("archiv auspacken", true, 3);
        assert_eq!(task(&outcome), Some("tar.extract"));
    }
}