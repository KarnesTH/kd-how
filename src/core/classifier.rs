use std::collections::{HashMap, HashSet};

const DIMENSIONS: u64 = 1 << 14;
const NAIVE_BAYES_WEIGHT: f32 = 0.5;
const SIMILAR_WORD: f32 = 0.35;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ranking {
    pub task: usize,
    pub score: f32,
}

pub struct Classifier {
    tasks: usize,
    word_counts: Vec<HashMap<String, f32>>,
    word_totals: Vec<f32>,
    vocabulary: usize,
    words: HashSet<String>,
    vectors: Vec<(usize, HashMap<u64, f32>)>,
    idf: HashMap<u64, f32>,
    documents: f32,
}

impl Classifier {
    /// Trains on documents of `(task index, tokens)`. Naive Bayes counts the tokens per task;
    /// the vector store keeps one TF-IDF vector per document built from the tokens and their
    /// character trigrams, hashed into 16384 dimensions.
    pub fn train(tasks: usize, documents: &[(usize, Vec<String>)]) -> Self {
        let mut word_counts = vec![HashMap::new(); tasks];
        let mut word_totals = vec![0.0; tasks];
        let mut vocabulary: HashMap<&str, ()> = HashMap::new();
        for (task, tokens) in documents {
            for token in tokens {
                *word_counts[*task].entry(token.clone()).or_insert(0.0) += 1.0;
                word_totals[*task] += 1.0;
                vocabulary.insert(token, ());
            }
        }

        let raw: Vec<(usize, HashMap<u64, f32>)> = documents
            .iter()
            .map(|(task, tokens)| (*task, Self::features(tokens)))
            .collect();
        let mut document_frequency: HashMap<u64, f32> = HashMap::new();
        for (_, features) in &raw {
            for dimension in features.keys() {
                *document_frequency.entry(*dimension).or_insert(0.0) += 1.0;
            }
        }
        let count = documents.len().max(1) as f32;
        let idf: HashMap<u64, f32> = document_frequency
            .into_iter()
            .map(|(dimension, frequency)| (dimension, (1.0 + count / frequency).ln()))
            .collect();
        let vectors = raw
            .into_iter()
            .map(|(task, features)| (task, Self::weigh(features, &idf, 1.0)))
            .collect();

        Classifier {
            tasks,
            word_counts,
            word_totals,
            vocabulary: vocabulary.len().max(1),
            words: vocabulary.keys().map(|word| word.to_string()).collect(),
            vectors,
            idf,
            documents: count,
        }
    }

    /// Ranks all tasks for the tokens, best first. The score is the mean of the naive Bayes
    /// probability (softmax over the log posteriors, unknown tokens skipped) and the highest
    /// cosine similarity between the query vector and any document of the task.
    pub fn rank(&self, tokens: &[String]) -> Vec<Ranking> {
        let probabilities = self.naive_bayes(tokens);
        let query = Self::weigh(
            Self::features(tokens),
            &self.idf,
            (1.0 + self.documents).ln(),
        );
        let mut similarity = vec![0.0f32; self.tasks];
        for (task, vector) in &self.vectors {
            let cosine: f32 = query
                .iter()
                .filter_map(|(dimension, weight)| vector.get(dimension).map(|other| weight * other))
                .sum();
            similarity[*task] = similarity[*task].max(cosine);
        }
        let mut ranking: Vec<Ranking> = (0..self.tasks)
            .map(|task| Ranking {
                task,
                score: NAIVE_BAYES_WEIGHT * probabilities[task]
                    + (1.0 - NAIVE_BAYES_WEIGHT) * similarity[task],
            })
            .collect();
        ranking.sort_by(|a, b| b.score.total_cmp(&a.score));
        ranking
    }

    /// Share of the words that the training data knows, exactly or as a similar word (Jaccard
    /// similarity of the character trigrams at least 0.35, which catches typos). 1 for no words.
    pub fn coverage(&self, words: &[String]) -> f32 {
        if words.is_empty() {
            return 1.0;
        }
        let known = words
            .iter()
            .filter(|word| {
                self.words.contains(*word) || {
                    let trigrams = Self::trigrams(word);
                    self.words.iter().any(|other| {
                        let others = Self::trigrams(other);
                        let shared = trigrams.intersection(&others).count() as f32;
                        shared / trigrams.union(&others).count() as f32 >= SIMILAR_WORD
                    })
                }
            })
            .count();
        known as f32 / words.len() as f32
    }

    /// Returns the character trigrams of `^word$`.
    fn trigrams(word: &str) -> HashSet<String> {
        let chars: Vec<char> = format!("^{word}$").chars().collect();
        chars
            .windows(3)
            .map(|window| window.iter().collect())
            .collect()
    }

    /// Multinomial naive Bayes with Laplace smoothing and equal priors. Tokens no task has seen
    /// are skipped; without any known token every task gets the same probability.
    fn naive_bayes(&self, tokens: &[String]) -> Vec<f32> {
        let known: Vec<&String> = tokens
            .iter()
            .filter(|token| {
                self.word_counts
                    .iter()
                    .any(|counts| counts.contains_key(*token))
            })
            .collect();
        let vocabulary = self.vocabulary as f32;
        let logs: Vec<f32> = (0..self.tasks)
            .map(|task| {
                known
                    .iter()
                    .map(|token| {
                        let count = self.word_counts[task].get(*token).copied().unwrap_or(0.0);
                        ((count + 1.0) / (self.word_totals[task] + vocabulary)).ln()
                    })
                    .sum()
            })
            .collect();
        let max = logs.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        let exps: Vec<f32> = logs.iter().map(|log| (log - max).exp()).collect();
        let sum: f32 = exps.iter().sum();
        exps.iter().map(|value| value / sum).collect()
    }

    /// Hashes every token and the character trigrams of `^token$` into dimensions with their
    /// counts.
    fn features(tokens: &[String]) -> HashMap<u64, f32> {
        let mut features = HashMap::new();
        for token in tokens {
            *features.entry(Self::hash(token)).or_insert(0.0) += 1.0;
            if token.contains(':') {
                continue;
            }
            for trigram in Self::trigrams(token) {
                *features
                    .entry(Self::hash(&format!("#{trigram}")))
                    .or_insert(0.0) += 1.0;
            }
        }
        features
    }

    /// Multiplies counts with their IDF (`unknown` for dimensions no document has) and scales
    /// the vector to length 1.
    fn weigh(
        features: HashMap<u64, f32>,
        idf: &HashMap<u64, f32>,
        unknown: f32,
    ) -> HashMap<u64, f32> {
        let mut vector: HashMap<u64, f32> = features
            .into_iter()
            .map(|(dimension, count)| {
                (
                    dimension,
                    count * idf.get(&dimension).copied().unwrap_or(unknown),
                )
            })
            .collect();
        let length = vector
            .values()
            .map(|weight| weight * weight)
            .sum::<f32>()
            .sqrt();
        if length > 0.0 {
            vector.values_mut().for_each(|weight| *weight /= length);
        }
        vector
    }

    /// FNV-1a hash of the text, reduced to `DIMENSIONS`.
    fn hash(text: &str) -> u64 {
        let mut hash: u64 = 0xcbf29ce484222325;
        for byte in text.bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x100000001b3);
        }
        hash % DIMENSIONS
    }
}
