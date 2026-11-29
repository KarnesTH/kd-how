use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};

use super::fnv;

const DIMENSIONS: u64 = 1 << 20;
const TRIGRAM_WEIGHT: f32 = 0.3;

pub type Vector = HashMap<u64, f32, Dimensions>;
type Dimensions = BuildHasherDefault<DimensionHasher>;

/// Hasher for dimensions: they are FNV hashes already, so the value is used as it is.
#[derive(Default)]
pub struct DimensionHasher(u64);

impl Hasher for DimensionHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.0 = (self.0 << 8) | u64::from(*byte);
        }
    }

    fn write_u64(&mut self, value: u64) {
        self.0 = value;
    }
}

pub struct VectorStore {
    vectors: Vec<Vector>,
    idf: Vector,
    words: HashSet<String>,
    unknown: f32,
}

impl VectorStore {
    /// Builds one TF-IDF vector per document from its tokens (weight 1) and the character
    /// trigrams of each token (weight 0.3), hashed into 2^20 dimensions and scaled to length 1.
    pub fn new(documents: &[Vec<String>]) -> Self {
        let raw: Vec<Vector> = documents
            .iter()
            .map(|tokens| Self::features(tokens))
            .collect();
        let mut document_frequency = Vector::default();
        for features in &raw {
            for dimension in features.keys() {
                *document_frequency.entry(*dimension).or_insert(0.0) += 1.0;
            }
        }
        let count = documents.len().max(1) as f32;
        let idf: Vector = document_frequency
            .into_iter()
            .map(|(dimension, frequency)| (dimension, (1.0 + count / frequency).ln()))
            .collect();
        let unknown = (1.0 + count).ln();
        let vectors = raw
            .into_iter()
            .map(|features| Self::weigh(features, &idf, unknown))
            .collect();
        VectorStore {
            vectors,
            idf,
            words: documents.iter().flatten().cloned().collect(),
            unknown,
        }
    }

    /// Turns tokens into a vector like the documents; dimensions no document has get the
    /// highest IDF.
    pub fn vector(&self, tokens: &[String]) -> Vector {
        Self::weigh(Self::features(tokens), &self.idf, self.unknown)
    }

    /// Cosine similarity between a vector and document `index`.
    pub fn similarity(&self, vector: &Vector, index: usize) -> f32 {
        let document = &self.vectors[index];
        vector
            .iter()
            .filter_map(|(dimension, weight)| document.get(dimension).map(|other| weight * other))
            .sum()
    }

    /// Similarity of concepts (each a list of alternative words) with document `index`: per
    /// concept the highest weight of its words in the document, summed and divided by the
    /// square root of the number of concepts.
    pub fn concept_similarity(&self, concepts: &[Vec<String>], index: usize) -> f32 {
        if concepts.is_empty() {
            return 0.0;
        }
        let document = &self.vectors[index];
        let sum: f32 = concepts
            .iter()
            .map(|concept| {
                concept
                    .iter()
                    .filter_map(|word| document.get(&Self::hash(word.as_bytes())))
                    .copied()
                    .fold(0.0, f32::max)
            })
            .sum();
        sum / (concepts.len() as f32).sqrt()
    }

    /// Checks whether any document contains the token.
    pub fn knows(&self, token: &str) -> bool {
        self.words.contains(token)
    }

    /// Hashes every token and the character trigrams of `^token$` (as `#` plus the trigram)
    /// into dimensions with their weights.
    fn features(tokens: &[String]) -> Vector {
        let mut features = Vector::default();
        let mut chars = Vec::new();
        for token in tokens {
            *features.entry(Self::hash(token.as_bytes())).or_insert(0.0) += 1.0;
            chars.clear();
            chars.push('^');
            chars.extend(token.chars());
            chars.push('$');
            for window in chars.windows(3) {
                let mut bytes = [0u8; 13];
                bytes[0] = b'#';
                let mut length = 1;
                for c in window {
                    length += c.encode_utf8(&mut bytes[length..]).len();
                }
                *features.entry(Self::hash(&bytes[..length])).or_insert(0.0) += TRIGRAM_WEIGHT;
            }
        }
        features
    }

    /// Multiplies counts with their IDF (`unknown` for dimensions no document has) and scales
    /// the vector to length 1.
    fn weigh(features: Vector, idf: &Vector, unknown: f32) -> Vector {
        let mut vector: Vector = features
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

    /// FNV-1a hash of the bytes, reduced to `DIMENSIONS`.
    fn hash(bytes: &[u8]) -> u64 {
        fnv(bytes) % DIMENSIONS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(text: &str) -> Vec<String> {
        text.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn the_document_with_the_words_is_most_similar() {
        let store = VectorStore::new(&[
            tokens("sort lin text"),
            tokens("revers result"),
            tokens("compar fil lin by lin"),
        ]);
        let query = store.vector(&tokens("sort lin"));
        assert!(store.similarity(&query, 0) > store.similarity(&query, 1));
        assert!(store.similarity(&query, 0) > store.similarity(&query, 2));
        assert!(store.knows("sort"));
        assert!(!store.knows("zzz"));
    }

    #[test]
    fn typos_still_match_through_trigrams() {
        let store = VectorStore::new(&[tokens("extract archiv"), tokens("delet fil")]);
        let query = store.vector(&tokens("extrakt"));
        assert!(store.similarity(&query, 0) > store.similarity(&query, 1));
    }
}
